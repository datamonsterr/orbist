use std::{net::SocketAddr, sync::Arc};

use russh::{
    client,
    keys::{HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKeyOrCertificate},
};

use crate::{NetError, Route, Stream};

pub struct SshTunnel {
    server: SocketAddr,
    user: String,
    key: Arc<PrivateKey>,
    host_fingerprint: String,
}

impl SshTunnel {
    #[must_use]
    pub fn new(server: SocketAddr, user: &str, key: PrivateKey, host_fingerprint: String) -> Self {
        Self {
            server,
            user: user.to_owned(),
            key: Arc::new(key),
            host_fingerprint,
        }
    }
}

struct PinnedHost(String);

impl client::Handler for PinnedHost {
    type Error = russh::Error;

    fn check_server_key(
        &mut self,
        offered: &PublicKeyOrCertificate,
    ) -> impl Future<Output = Result<bool, Self::Error>> + Send {
        let pinned = match offered {
            PublicKeyOrCertificate::PublicKey { key, .. } => {
                key.fingerprint(HashAlg::Sha256).to_string() == self.0
            }
            PublicKeyOrCertificate::Certificate(_) => false,
        };
        std::future::ready(Ok(pinned))
    }
}

#[allow(clippy::needless_pass_by_value)]
fn failed(error: impl ToString) -> NetError {
    NetError::Ssh(error.to_string())
}

impl Route for SshTunnel {
    async fn open(&self, address: SocketAddr) -> Result<Stream, NetError> {
        let mut session = client::connect(
            Arc::new(client::Config::default()),
            self.server,
            PinnedHost(self.host_fingerprint.clone()),
        )
        .await
        .map_err(failed)?;
        let key = PrivateKeyWithHashAlg::new(Arc::clone(&self.key), None);
        let authorized = session
            .authenticate_publickey(&self.user, key)
            .await
            .map_err(failed)?;
        if !authorized.success() {
            return Err(failed("the key is not authorized"));
        }
        let channel = session
            .channel_open_direct_tcpip(
                address.ip().to_string(),
                address.port().into(),
                "127.0.0.1",
                0,
            )
            .await
            .map_err(failed)?;
        Ok(Box::new(channel.into_stream()))
    }
}
