use orbist_mobile::tls;
use rustls::{
    ClientConfig, DigitallySignedStruct, SignatureScheme,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{aws_lc_rs, verify_tls13_signature},
    pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime},
    version::TLS13,
};
use serde_json::json;
use std::{net::SocketAddr, sync::Arc};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio_rustls::{TlsConnector, client::TlsStream};

#[derive(Debug)]
struct Pinned(String);

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if tls::pin(end_entity).ok().as_ref() == Some(&self.0) {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General("another pin".to_owned()))
        }
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _certificate: &CertificateDer<'_>,
        _signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::General("TLS 1.3 only".to_owned()))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let algorithms = aws_lc_rs::default_provider().signature_verification_algorithms;
        verify_tls13_signature(message, certificate, signature, &algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        aws_lc_rs::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

pub struct Handset {
    pub certificate: CertificateDer<'static>,
    key: Vec<u8>,
}

impl Handset {
    pub fn new() -> Self {
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        let cert = rcgen::CertificateParams::new(vec!["phone".to_owned()])
            .unwrap()
            .self_signed(&key)
            .unwrap();
        Self {
            certificate: cert.der().clone(),
            key: key.serialize_der(),
        }
    }

    pub async fn dial(
        &self,
        address: SocketAddr,
        pin: &str,
    ) -> std::io::Result<TlsStream<TcpStream>> {
        let config = ClientConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
            .with_protocol_versions(&[&TLS13])
            .unwrap()
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(Pinned(pin.to_owned())))
            .with_client_auth_cert(
                vec![self.certificate.clone()],
                PrivateKeyDer::from(PrivatePkcs8KeyDer::from(self.key.clone())),
            )
            .unwrap();
        let stream = TcpStream::connect(address).await?;
        let name = ServerName::try_from("orbist.home").unwrap();
        let stream = TlsConnector::from(Arc::new(config))
            .connect(name, stream)
            .await?;
        Ok(stream)
    }

    pub async fn pair(&self, address: SocketAddr, pin: &str, code: &str) -> anyhow::Result<String> {
        let mut stream = self.dial(address, pin).await?;
        let body =
            json!({"code":code,"system":"android","kind":"view","name":"Pocket"}).to_string();
        let request = format!(
            "POST /pair HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(request.as_bytes()).await?;
        let mut response = String::new();
        stream.read_to_string(&mut response).await?;
        Ok(response)
    }

    pub async fn connect(
        &self,
        address: SocketAddr,
        pin: &str,
    ) -> anyhow::Result<tokio_tungstenite::WebSocketStream<TlsStream<TcpStream>>> {
        let (ws, _) = tokio_tungstenite::client_async(
            format!("wss://{address}/connection"),
            self.dial(address, pin).await?,
        )
        .await?;
        Ok(ws)
    }
}
use anyhow::{Context, Result};
use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::Value;
use std::time::Duration;
use tokio_tungstenite::{WebSocketStream, tungstenite::Message};
pub type Socket = WebSocketStream<TlsStream<TcpStream>>;

pub async fn exchange(ws: &mut Socket, frame: Value) -> Result<Value> {
    ws.send(Message::text(frame.to_string())).await?;
    loop {
        let message = tokio::time::timeout(Duration::from_secs(10), ws.next())
            .await?
            .context("closed")??;
        let reply: Value = serde_json::from_str(message.to_text()?)?;
        if reply["t"] != "push" {
            assert_eq!(reply["id"], frame["id"]);
            return Ok(reply);
        }
    }
}
