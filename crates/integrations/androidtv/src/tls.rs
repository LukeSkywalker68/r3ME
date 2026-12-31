//! TLS as the TV wants it: our self-signed client certificate, and no verification of the TV's own, which is
//! self-signed too. Pairing is what ties the two certificates together, through the code's hash.

use crate::credentials::Credentials;
use crate::endpoint::Endpoint;
use crate::error::{Error, Result};
use rustls::pki_types::ServerName;
use rustls::ClientConfig;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpStream;
use tokio_rustls::client::TlsStream;
use tokio_rustls::TlsConnector;
pub use r3cui_sdk::ws::tls::provider;
use r3cui_sdk::ws::tls::AcceptAnyServer;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// What the TV's network has not taken after this long never gets there: the connection is lost. While keys go out nothing else
/// tells, as the TV says nothing to them, and pings only when it hears nothing.
#[cfg(target_os = "linux")]
const UNTAKEN: Duration = Duration::from_secs(16);

pub fn client_config(credentials: &Credentials) -> Result<Arc<ClientConfig>> {
    let provider = provider();
    let mut config = ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(AcceptAnyServer(provider)))
        .with_client_auth_cert(vec![credentials.cert_der()?], credentials.key_der()?)?;
    // A resumed session skips the TV's check of our certificate, which would hide that it has forgotten us.
    config.resumption = rustls::client::Resumption::disabled();
    Ok(Arc::new(config))
}

pub struct Tv {
    pub stream: TlsStream<TcpStream>,
    pub cert: Vec<u8>,
}

pub async fn dial(endpoint: &Endpoint, port: u16, config: Arc<ClientConfig>) -> Result<Tv> {
    let name = ServerName::try_from(endpoint.host.clone()).map_err(|e| Error::Certificate(e.to_string()))?;
    let connecting = async {
        let tcp = TcpStream::connect((endpoint.host.as_str(), port)).await?;
        tcp.set_nodelay(true)?;
        #[cfg(target_os = "linux")]
        if let Err(e) = socket2::SockRef::from(&tcp).set_tcp_user_timeout(Some(UNTAKEN)) {
            tracing::debug!("androidtv: a lost connection is noticed late: {e}");
        }
        TlsConnector::from(config).connect(name, tcp).await.map_err(Error::from_read)
    };
    let stream = tokio::time::timeout(CONNECT_TIMEOUT, connecting).await.map_err(|_| Error::Timeout)??;
    let cert = stream.get_ref().1.peer_certificates().and_then(|c| c.first()).ok_or(Error::Certificate("the TV sent no certificate".into()))?.to_vec();
    Ok(Tv { stream, cert })
}
