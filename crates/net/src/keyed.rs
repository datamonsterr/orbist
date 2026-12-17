use std::{
    collections::BTreeMap,
    future::Future,
    net::SocketAddr,
    sync::{Arc, PoisonError, RwLock},
    time::Duration,
};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use orbist_protocol::{Envelope, Message, NodeKey, PeerIdentity, Refusal, TailnetId};
use rustls::{
    ClientConfig, DigitallySignedStruct, DistinguishedName, ServerConfig, SignatureScheme,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{CryptoProvider, aws_lc_rs, verify_tls13_signature},
    pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime},
    server::{
        ParsedCertificate,
        danger::{ClientCertVerified, ClientCertVerifier},
    },
    version::TLS13,
};
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncRead, AsyncWrite, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::timeout,
};
use tokio_rustls::{TlsAcceptor, TlsConnector};

use crate::{Connection, FramedConnection, NetError, Transport, verify_pinned};

const NAME: &str = "orbist.device";
const PATIENCE: Duration = Duration::from_secs(10);

pub trait Duplex: AsyncRead + AsyncWrite + Unpin + Send {}

impl<T: AsyncRead + AsyncWrite + Unpin + Send> Duplex for T {}

pub type Stream = Box<dyn Duplex>;

pub trait Route: Send + Sync {
    fn open(&self, address: SocketAddr) -> impl Future<Output = Result<Stream, NetError>> + Send;
}

pub struct Direct;

impl Route for Direct {
    async fn open(&self, address: SocketAddr) -> Result<Stream, NetError> {
        let stream = TcpStream::connect(address)
            .await
            .map_err(|_| NetError::Unreachable(address))?;
        Ok(Box::new(stream))
    }
}

#[allow(clippy::needless_pass_by_value)]
fn unusable(error: impl ToString) -> NetError {
    NetError::DeviceKey(error.to_string())
}

fn fingerprint_of(certificate: &CertificateDer<'_>) -> Result<String, NetError> {
    let parsed = ParsedCertificate::try_from(certificate).map_err(unusable)?;
    let public_key = parsed.subject_public_key_info();
    Ok(URL_SAFE_NO_PAD.encode(Sha256::digest(public_key.as_ref())))
}

#[derive(Clone)]
pub struct DeviceKey {
    certificate: Vec<u8>,
    secret: Vec<u8>,
}

impl DeviceKey {
    pub fn generate() -> Result<Self, NetError> {
        let made = rcgen::generate_simple_self_signed(vec![NAME.to_owned()]).map_err(unusable)?;
        Ok(Self {
            certificate: made.cert.der().to_vec(),
            secret: made.signing_key.serialize_der(),
        })
    }

    #[must_use]
    pub fn from_der(certificate: Vec<u8>, secret: Vec<u8>) -> Self {
        Self {
            certificate,
            secret,
        }
    }

    #[must_use]
    pub fn certificate(&self) -> &[u8] {
        &self.certificate
    }

    #[must_use]
    pub fn secret(&self) -> &[u8] {
        &self.secret
    }

    pub fn fingerprint(&self) -> Result<String, NetError> {
        fingerprint_of(&CertificateDer::from(self.certificate.as_slice()))
    }

    fn chain(&self) -> (Vec<CertificateDer<'static>>, PrivateKeyDer<'static>) {
        (
            vec![CertificateDer::from(self.certificate.clone())],
            PrivateKeyDer::from(PrivatePkcs8KeyDer::from(self.secret.clone())),
        )
    }
}

#[derive(Debug, Clone, Default)]
pub struct Roster(Arc<RwLock<BTreeMap<String, PeerIdentity>>>);

impl Roster {
    pub fn trust(&self, fingerprint: String, identity: PeerIdentity) {
        self.0
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(fingerprint, identity);
    }

    pub fn forget(&self, fingerprint: &str) {
        self.0
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(fingerprint);
    }

    fn known(
        &self,
        certificates: Option<&[CertificateDer<'_>]>,
        address: SocketAddr,
    ) -> Result<PeerIdentity, NetError> {
        let certificate = certificates
            .and_then(<[_]>::first)
            .ok_or(NetError::UnknownPeer(address))?;
        let fingerprint = fingerprint_of(certificate)?;
        self.0
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&fingerprint)
            .cloned()
            .ok_or(NetError::UnknownPeer(address))
    }
}

#[derive(Debug)]
struct ProvenKey(Arc<CryptoProvider>);

impl ProvenKey {
    fn signed(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(
            message,
            certificate,
            signature,
            &self.0.signature_verification_algorithms,
        )
    }

    fn schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

fn older() -> rustls::Error {
    rustls::Error::General("TLS 1.3 only".to_owned())
}

impl ServerCertVerifier for ProvenKey {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _certificate: &CertificateDer<'_>,
        _signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(older())
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.signed(message, certificate, signature)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.schemes()
    }
}

impl ClientCertVerifier for ProvenKey {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> Result<ClientCertVerified, rustls::Error> {
        Ok(ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _certificate: &CertificateDer<'_>,
        _signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(older())
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.signed(message, certificate, signature)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.schemes()
    }
}

pub struct KeyedTransport<R> {
    route: R,
    identity: PeerIdentity,
    roster: Roster,
    listener: TcpListener,
    address: SocketAddr,
    connector: TlsConnector,
    acceptor: TlsAcceptor,
    patience: Duration,
}

impl<R: Route> KeyedTransport<R> {
    pub async fn bind(
        route: R,
        identity: PeerIdentity,
        key: DeviceKey,
        roster: Roster,
        address: SocketAddr,
    ) -> Result<Self, NetError> {
        orbist_trace::skip!("The caller records node.bind_failed with the address and error kind");
        let provider = Arc::new(aws_lc_rs::default_provider());
        let verifier = Arc::new(ProvenKey(Arc::clone(&provider)));
        let (chain, secret) = key.chain();
        let client = ClientConfig::builder_with_provider(Arc::clone(&provider))
            .with_protocol_versions(&[&TLS13])
            .map_err(unusable)?
            .dangerous()
            .with_custom_certificate_verifier(Arc::clone(&verifier) as Arc<dyn ServerCertVerifier>)
            .with_client_auth_cert(chain, secret)
            .map_err(unusable)?;
        let (chain, secret) = key.chain();
        let server = ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&TLS13])
            .map_err(unusable)?
            .with_client_cert_verifier(verifier)
            .with_single_cert(chain, secret)
            .map_err(unusable)?;
        let listener = TcpListener::bind(address)
            .await
            .map_err(|source| NetError::Bind { address, source })?;
        Ok(Self {
            route,
            identity,
            roster,
            address: listener.local_addr()?,
            listener,
            connector: TlsConnector::from(Arc::new(client)),
            acceptor: TlsAcceptor::from(Arc::new(server)),
            patience: PATIENCE,
        })
    }

    #[must_use]
    pub fn patient_for(mut self, patience: Duration) -> Self {
        self.patience = patience;
        self
    }

    #[must_use]
    pub fn roster(&self) -> &Roster {
        orbist_trace::skip!(
            "KeyedTransport < R >::roster is a read-only or arithmetic helper for the keyed transport wrapper; its caller records any transition"
        );
        &self.roster
    }

    #[must_use]
    pub fn patience(&self) -> Duration {
        orbist_trace::skip!(
            "KeyedTransport < R >::patience is a read-only or arithmetic helper for the keyed transport wrapper; its caller records any transition"
        );
        self.patience
    }

    pub async fn dial_stream(
        &self,
        stream: Stream,
        address: SocketAddr,
    ) -> Result<FramedConnection<Stream>, NetError> {
        orbist_trace::skip!(
            "KeyedTransport < R >::dial_stream is a deterministic or low-level step of the keyed transport wrapper and its owning caller records the resulting state change"
        );
        let handshake = async {
            let name = hello_name(&self.identity.device_name)?;
            let stream = self.connector.connect(name, stream).await?;
            let peer = self
                .roster
                .known(stream.get_ref().1.peer_certificates(), address)?;
            Ok(FramedConnection::new(peer, Box::new(stream) as Stream))
        };
        timeout(self.patience, handshake)
            .await
            .map_err(|_| NetError::TimedOut)?
    }

    pub async fn connect_stream(
        &self,
        stream: Stream,
        address: SocketAddr,
        pinned: &PeerIdentity,
    ) -> Result<FramedConnection<Stream>, NetError> {
        orbist_trace::skip!(
            "KeyedTransport < R >::connect_stream is a deterministic or low-level step of the keyed transport wrapper and its owning caller records the resulting state change"
        );
        let connection = self.dial_stream(stream, address).await?;
        verify_pinned(connection.peer(), pinned)?;
        Ok(connection)
    }

    pub async fn accept_stream(
        &self,
        stream: Stream,
        address: SocketAddr,
    ) -> Result<FramedConnection<Stream>, NetError> {
        orbist_trace::skip!(
            "KeyedTransport < R >::accept_stream is a deterministic or low-level step of the keyed transport wrapper and its owning caller records the resulting state change"
        );
        self.admit(stream, address, false).await
    }

    async fn admit(
        &self,
        stream: Stream,
        address: SocketAddr,
        explain: bool,
    ) -> Result<FramedConnection<Stream>, NetError> {
        orbist_trace::skip!(
            "KeyedTransport < R >::admit is a deterministic or low-level step of the keyed transport wrapper and its owning caller records the resulting state change"
        );
        let handshake = async {
            let mut stream = self.acceptor.accept(stream).await?;
            let certificates = stream.get_ref().1.peer_certificates();
            match self.roster.known(certificates, address) {
                Ok(peer) => Ok(FramedConnection::new(peer, Box::new(stream) as Stream)),
                Err(NetError::UnknownPeer(_)) => {
                    let name = stream
                        .get_ref()
                        .1
                        .server_name()
                        .filter(|seen| *seen != NAME)
                        .map(str::to_owned);
                    let key = certificates
                        .and_then(<[CertificateDer<'_>]>::first)
                        .and_then(|certificate| fingerprint_of(certificate).ok())
                        .map(|fingerprint| fingerprint.chars().take(8).collect());
                    if explain {
                        explain_refusal(&mut stream).await;
                    }
                    Err(NetError::Unpinned { address, key, name })
                }
                Err(error) => Err(error),
            }
        };
        timeout(self.patience, handshake)
            .await
            .map_err(|_| NetError::TimedOut)?
    }

    /// Pairing only. Authenticate the presented key before trusting any frames.
    pub async fn dial_for_pairing(
        &self,
        address: SocketAddr,
    ) -> Result<FramedConnection<Stream>, NetError> {
        orbist_trace::skip!("The pairing exchange authenticates this provisional TLS peer");
        let handshake = async {
            let stream = self.route.open(address).await?;
            let name = hello_name(&self.identity.device_name)?;
            let stream = self.connector.connect(name, stream).await?;
            let certificate = stream
                .get_ref()
                .1
                .peer_certificates()
                .and_then(<[CertificateDer<'_>]>::first)
                .ok_or(NetError::UnknownPeer(address))?;
            let peer = PeerIdentity {
                node_key: NodeKey(fingerprint_of(certificate)?),
                tailnet_id: TailnetId("unverified".to_owned()),
                device_name: String::new(),
            };
            Ok(FramedConnection::new(peer, Box::new(stream) as Stream))
        };
        timeout(self.patience, handshake)
            .await
            .map_err(|_| NetError::TimedOut)?
    }

    pub async fn accept_unverified(&self) -> Result<FramedConnection<Stream>, NetError> {
        orbist_trace::skip!(
            "KeyedTransport < R >::accept_unverified is a deterministic or low-level step of the keyed transport wrapper and its owning caller records the resulting state change"
        );
        let (stream, address) = self.listener.accept().await?;
        let handshake = async {
            let stream = self.acceptor.accept(Box::new(stream) as Stream).await?;
            let certificate = stream
                .get_ref()
                .1
                .peer_certificates()
                .and_then(<[CertificateDer<'_>]>::first)
                .ok_or(NetError::UnknownPeer(address))?;
            let fingerprint = fingerprint_of(certificate)?;
            let peer = PeerIdentity {
                node_key: NodeKey(fingerprint),
                tailnet_id: TailnetId("unverified".to_owned()),
                device_name: String::new(),
            };
            Ok(FramedConnection::new(peer, Box::new(stream) as Stream))
        };
        timeout(self.patience, handshake)
            .await
            .map_err(|_| NetError::TimedOut)?
    }
}

impl<R: Route> Transport for KeyedTransport<R> {
    type Connection = FramedConnection<Stream>;

    fn local_identity(&self) -> &PeerIdentity {
        &self.identity
    }

    fn local_address(&self) -> SocketAddr {
        self.address
    }

    async fn dial_unverified(&self, address: SocketAddr) -> Result<Self::Connection, NetError> {
        orbist_trace::skip!(
            "<KeyedTransport < R > as Transport>::dial_unverified is a deterministic or low-level step of the keyed transport wrapper and its owning caller records the resulting state change"
        );
        let handshake = async {
            let stream = self.route.open(address).await?;
            self.dial_stream(stream, address).await
        };
        timeout(self.patience, handshake)
            .await
            .map_err(|_| NetError::TimedOut)?
    }

    async fn accept(&self) -> Result<Self::Connection, NetError> {
        orbist_trace::skip!(
            "<KeyedTransport < R > as Transport>::accept is a deterministic or low-level step of the keyed transport wrapper and its owning caller records the resulting state change"
        );
        let (stream, address) = self.listener.accept().await?;
        self.admit(Box::new(stream), address, true).await
    }
}

fn hello_name(device: &str) -> Result<ServerName<'static>, NetError> {
    orbist_trace::skip!("Pure conversion of the device name into a TLS server name");
    let label: String = device
        .chars()
        .map(|letter| {
            let letter = letter.to_ascii_lowercase();
            if letter.is_ascii_lowercase() || letter.is_ascii_digit() {
                letter
            } else {
                '-'
            }
        })
        .take(63)
        .collect();
    let label = label.trim_matches('-').to_owned();
    let chosen = if label.is_empty() {
        NAME.to_owned()
    } else {
        label
    };
    ServerName::try_from(chosen)
        .or_else(|_| ServerName::try_from(NAME.to_owned()))
        .map_err(unusable)
}

async fn explain_refusal<S: AsyncWrite + Unpin>(stream: &mut S) {
    orbist_trace::event!("keyed.refusal_sent");
    let Ok(frame) = Envelope::new(Message::Refused {
        reason: Refusal::NotEnrolled,
    })
    .encode() else {
        return;
    };
    let Ok(length) = u32::try_from(frame.len()) else {
        return;
    };
    let sent = async {
        stream.write_u32(length).await?;
        stream.write_all(&frame).await?;
        stream.flush().await?;
        stream.shutdown().await
    };
    let _ignored = timeout(Duration::from_secs(1), sent).await;
}
