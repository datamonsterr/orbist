use std::{
    fs,
    io::{self, Write as _},
    path::Path,
    sync::Arc,
};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use rustls::{
    DigitallySignedStruct, DistinguishedName, ServerConfig, SignatureScheme,
    client::danger::HandshakeSignatureValid,
    crypto::{CryptoProvider, aws_lc_rs, verify_tls13_signature},
    pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, UnixTime},
    server::{
        ParsedCertificate,
        danger::{ClientCertVerified, ClientCertVerifier},
    },
    version::TLS13,
};
use sha2::{Digest, Sha256};

pub(crate) struct Identity {
    certificate: CertificateDer<'static>,
    key: Vec<u8>,
    pub pin: String,
}

pub(crate) fn pin(certificate: &CertificateDer<'_>) -> io::Result<String> {
    let parsed = ParsedCertificate::try_from(certificate).map_err(io::Error::other)?;
    let spki = parsed.subject_public_key_info();
    Ok(URL_SAFE_NO_PAD.encode(Sha256::digest(spki.as_ref())))
}

fn keep(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut options = fs::File::options();
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let next = path.with_extension("next");
    let mut file = options
        .write(true)
        .create(true)
        .truncate(true)
        .open(&next)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(next, path)
}

impl Identity {
    pub(crate) fn load(directory: &Path) -> io::Result<Self> {
        let folder = directory.join("phone");
        fs::create_dir_all(&folder)?;
        let certificate = folder.join("home.cert");
        let key = folder.join("home.key");
        if !certificate.exists() {
            let made = rcgen::generate_simple_self_signed(vec!["orbist.home".to_owned()])
                .map_err(io::Error::other)?;
            keep(&key, &made.signing_key.serialize_der())?;
            keep(&certificate, made.cert.der())?;
        }
        let certificate = CertificateDer::from(fs::read(certificate)?);
        Ok(Self {
            pin: pin(&certificate)?,
            certificate,
            key: fs::read(key)?,
        })
    }

    pub(crate) fn server(&self) -> io::Result<ServerConfig> {
        let provider = Arc::new(aws_lc_rs::default_provider());
        let key = PrivateKeyDer::from(PrivatePkcs8KeyDer::from(self.key.clone()));
        ServerConfig::builder_with_provider(Arc::clone(&provider))
            .with_protocol_versions(&[&TLS13])
            .map_err(io::Error::other)?
            .with_client_cert_verifier(Arc::new(AnyPhone(provider)))
            .with_single_cert(vec![self.certificate.clone()], key)
            .map_err(io::Error::other)
    }
}

#[derive(Debug)]
struct AnyPhone(Arc<CryptoProvider>);

impl ClientCertVerifier for AnyPhone {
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
        Err(rustls::Error::General("TLS 1.3 only".to_owned()))
    }

    fn verify_tls13_signature(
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

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}
