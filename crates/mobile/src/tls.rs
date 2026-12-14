use anyhow::Result;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use rcgen::{CertificateParams, KeyPair};
use ring::digest::{SHA256, digest};
use std::sync::Arc;
use tokio_rustls::{
    TlsAcceptor,
    rustls::{
        self, DigitallySignedStruct, DistinguishedName, Error, SignatureScheme,
        client::danger::HandshakeSignatureValid,
        pki_types::{CertificateDer, PrivatePkcs8KeyDer, UnixTime},
        server::{
            ParsedCertificate,
            danger::{ClientCertVerified, ClientCertVerifier},
        },
    },
};

pub fn pin(cert: &CertificateDer<'_>) -> Result<String, Error> {
    let spki = ParsedCertificate::try_from(cert)?.subject_public_key_info();
    Ok(URL_SAFE_NO_PAD.encode(digest(&SHA256, spki.as_ref())))
}

// Native identities are self-signed. Authenticate possession during TLS,
// then authorize the verified SPKI against current grants for every request.
#[derive(Debug)]
struct Phone;
impl ClientCertVerifier for Phone {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }
    fn verify_client_cert(
        &self,
        leaf: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: UnixTime,
    ) -> Result<ClientCertVerified, Error> {
        pin(leaf)?;
        Ok(ClientCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        Err(Error::General("TLS 1.3 required".into()))
    }
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        if signature.scheme != SignatureScheme::ECDSA_NISTP256_SHA256 {
            return Err(Error::General("P-256 required".into()));
        }
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            signature,
            &provider().signature_verification_algorithms,
        )
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ECDSA_NISTP256_SHA256]
    }
}

pub fn server(key: &KeyPair) -> Result<(TlsAcceptor, String)> {
    anyhow::ensure!(
        key.is_compatible(&rcgen::PKCS_ECDSA_P256_SHA256),
        "expected a P-256 identity"
    );
    let cert = CertificateParams::new(vec!["localhost".into()])?.self_signed(key)?;
    let mut config = rustls::ServerConfig::builder_with_provider(Arc::new(provider()))
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_client_cert_verifier(Arc::new(Phone))
        .with_single_cert(
            vec![cert.der().clone()],
            PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
        )?;
    config.send_tls13_tickets = 0;
    Ok((Arc::new(config).into(), pin(cert.der())?))
}

// Select ring explicitly even if another workspace member enables a second
// provider. Native clients use classical P-256 identities and TLS 1.3.
#[allow(
    deprecated,
    reason = "ring provider does not support post-quantum key exchange"
)]
pub(super) fn provider() -> rustls::crypto::CryptoProvider {
    rustls::crypto::ring::default_provider()
}
