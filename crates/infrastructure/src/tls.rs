//! TLS to the household server, with certificate pinning.
//!
//! A home server usually has a self-signed certificate, which no public
//! authority vouches for. The first time, the app shows the certificate's
//! SHA-256 fingerprint, the user compares it with the one the server prints,
//! and from then on the app accepts that exact certificate and nothing else.
//! A server with a publicly trusted certificate needs no pin; it is checked
//! against the bundled public roots as usual.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use larder_application::error::{AppError, AppResult};
use larder_application::ports::Probe;
use rustls::client::WebPkiServerVerifier;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, WebPkiSupportedAlgorithms};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme};
use sha2::{Digest, Sha256};

/// Carried in the TLS error when a pinned server shows another certificate,
/// so the failure can be told apart from an unreachable server.
const PIN_MISMATCH: &str = "larder: the server's certificate does not match the pinned one";
/// Ends a probe's handshake once the certificate has been seen.
const PROBE_DONE: &str = "larder: certificate captured";

/// SHA-256 of a DER certificate, lowercase hex.
pub fn fingerprint(cert: &[u8]) -> String {
    Sha256::digest(cert)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

fn public_roots(provider: &Arc<CryptoProvider>) -> Arc<WebPkiServerVerifier> {
    let roots = RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider.clone())
        .build()
        .expect("the bundled roots are valid")
}

/// Accepts exactly the pinned certificate when there is a pin, and
/// otherwise only certificates from a public authority.
#[derive(Debug)]
struct PinnedVerifier {
    pin: Option<String>,
    public: Arc<WebPkiServerVerifier>,
    algorithms: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for PinnedVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        match &self.pin {
            // The pin replaces the authority, the host name and the dates:
            // the user vouched for this exact certificate. The handshake
            // signature is still checked below, so only the holder of its
            // private key can complete it.
            Some(pin) if *pin == fingerprint(end_entity) => Ok(ServerCertVerified::assertion()),
            Some(_) => Err(rustls::Error::General(PIN_MISMATCH.into())),
            None => self.public.verify_server_cert(
                end_entity,
                intermediates,
                server_name,
                ocsp_response,
                now,
            ),
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

/// TLS settings for requests to the household server.
pub fn client_config(pin: Option<&str>) -> ClientConfig {
    let provider = provider();
    let verifier = PinnedVerifier {
        pin: pin.map(str::to_lowercase),
        public: public_roots(&provider),
        algorithms: provider.signature_verification_algorithms,
    };
    ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("ring supports the default protocol versions")
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth()
}

/// Records the certificate a server shows, and whether a public authority
/// vouches for it, then aborts the handshake.
#[derive(Debug)]
struct CapturingVerifier {
    public: Arc<WebPkiServerVerifier>,
    algorithms: WebPkiSupportedAlgorithms,
    seen: Mutex<Option<Probe>>,
}

impl ServerCertVerifier for CapturingVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let trusted = self
            .public
            .verify_server_cert(end_entity, intermediates, server_name, ocsp_response, now)
            .is_ok();
        let probe = if trusted {
            Probe::Trusted
        } else {
            Probe::Unverified {
                fingerprint: fingerprint(end_entity),
            }
        };
        *self.seen.lock().unwrap_or_else(|e| e.into_inner()) = Some(probe);
        Err(rustls::Error::General(PROBE_DONE.into()))
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

/// Looks at the certificate of the server at `url` (`https://host[:port]`).
/// The handshake is aborted as soon as the certificate arrives, so nothing
/// is sent to a server the user has not confirmed yet.
pub async fn probe(url: &str) -> AppResult<Probe> {
    let parsed = reqwest::Url::parse(url).map_err(|_| AppError::NoServer)?;
    if parsed.scheme() != "https" {
        return Err(AppError::InsecureUrl);
    }
    let host = parsed.host_str().ok_or(AppError::NoServer)?;
    // IPv6 literals come bracketed in URLs.
    let host = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_string();
    let port = parsed.port_or_known_default().unwrap_or(443);
    let name = ServerName::try_from(host.clone()).map_err(|_| AppError::NoServer)?;

    let provider = provider();
    let verifier = Arc::new(CapturingVerifier {
        public: public_roots(&provider),
        algorithms: provider.signature_verification_algorithms,
        seen: Mutex::new(None),
    });
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("ring supports the default protocol versions")
        .dangerous()
        .with_custom_certificate_verifier(verifier.clone())
        .with_no_client_auth();

    let connect = async {
        let tcp = tokio::net::TcpStream::connect((host.as_str(), port)).await?;
        tokio_rustls::TlsConnector::from(Arc::new(config))
            .connect(name, tcp)
            .await
    };
    let outcome = tokio::time::timeout(Duration::from_secs(10), connect).await;
    if let Some(probe) = verifier
        .seen
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
    {
        return Ok(probe);
    }
    Err(AppError::Network(match outcome {
        Err(_) => "the server did not answer in time".into(),
        Ok(Err(e)) => format!("cannot reach the server: {e}"),
        Ok(Ok(_)) => "the server did not show a certificate".into(),
    }))
}

/// The rustls error in `e`, looking inside I/O errors, which the HTTP
/// stack nests (and whose `source()` skips the error they wrap).
fn rustls_error<'a>(e: &'a (dyn std::error::Error + 'static)) -> Option<&'a rustls::Error> {
    if let Some(tls) = e.downcast_ref::<rustls::Error>() {
        return Some(tls);
    }
    let inner = e.downcast_ref::<std::io::Error>()?.get_ref()?;
    rustls_error(inner)
}

/// Maps a request failure, telling certificate problems apart from an
/// unreachable server.
pub fn classify(error: &(dyn std::error::Error + 'static)) -> Option<AppError> {
    let mut current = Some(error);
    while let Some(e) = current {
        let tls = rustls_error(e);
        match tls {
            Some(rustls::Error::General(m)) if m == PIN_MISMATCH => {
                return Some(AppError::CertificateChanged);
            }
            Some(rustls::Error::InvalidCertificate(_)) => {
                return Some(AppError::UntrustedCertificate);
            }
            _ => {}
        }
        current = e.source();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::HttpServerGateway;
    use larder_application::ports::{ServerAddress, ServerGateway};
    use rustls::ServerConfig;
    use rustls::pki_types::PrivateKeyDer;
    use rustls::pki_types::pem::PemObject;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// A one-route HTTPS server with a fresh self-signed certificate,
    /// answering `/auth/login` with a token. Returns its URL, the
    /// certificate's fingerprint and how many requests it has read.
    async fn https_server() -> (String, String, Arc<Mutex<u32>>) {
        let key = rcgen::KeyPair::generate().unwrap();
        let cert = rcgen::CertificateParams::new(vec!["localhost".into()])
            .unwrap()
            .self_signed(&key)
            .unwrap();
        let pin = fingerprint(cert.der());
        let config = ServerConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![cert.der().clone()],
                PrivateKeyDer::from_pem_slice(key.serialize_pem().as_bytes()).unwrap(),
            )
            .unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!(
            "https://127.0.0.1:{}",
            listener.local_addr().unwrap().port()
        );
        let requests = Arc::new(Mutex::new(0));
        let counter = requests.clone();
        tokio::spawn(async move {
            loop {
                let (tcp, _) = listener.accept().await.unwrap();
                let acceptor = acceptor.clone();
                let counter = counter.clone();
                tokio::spawn(async move {
                    let Ok(mut tls) = acceptor.accept(tcp).await else {
                        return;
                    };
                    let mut buf = [0u8; 4096];
                    if tls.read(&mut buf).await.unwrap_or(0) == 0 {
                        return;
                    }
                    *counter.lock().unwrap() += 1;
                    let body = r#"{"token":"secret-token"}"#;
                    let response = format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = tls.write_all(response.as_bytes()).await;
                    let _ = tls.shutdown().await;
                });
            }
        });
        (url, pin, requests)
    }

    async fn login(url: &str, pin: Option<&str>) -> AppResult<String> {
        HttpServerGateway::new()
            .login(
                &ServerAddress {
                    url: url.into(),
                    fingerprint: pin.map(str::to_string),
                },
                "ana",
                "pw",
            )
            .await
    }

    #[tokio::test]
    async fn probe_reports_the_fingerprint_without_sending_a_request() {
        let (url, pin, requests) = https_server().await;
        assert_eq!(
            probe(&url).await.unwrap(),
            Probe::Unverified { fingerprint: pin }
        );
        assert_eq!(*requests.lock().unwrap(), 0);
    }

    #[tokio::test]
    async fn the_pinned_certificate_is_accepted() {
        let (url, pin, requests) = https_server().await;
        assert_eq!(login(&url, Some(&pin)).await.unwrap(), "secret-token");
        assert_eq!(*requests.lock().unwrap(), 1);
    }

    #[tokio::test]
    async fn the_pin_is_case_insensitive() {
        let (url, pin, _) = https_server().await;
        assert!(login(&url, Some(&pin.to_uppercase())).await.is_ok());
    }

    #[tokio::test]
    async fn another_certificate_is_refused_before_anything_is_sent() {
        let (url, _, requests) = https_server().await;
        let wrong = "0".repeat(64);
        assert_eq!(
            login(&url, Some(&wrong)).await.unwrap_err(),
            AppError::CertificateChanged
        );
        assert_eq!(*requests.lock().unwrap(), 0);
    }

    #[tokio::test]
    async fn without_a_pin_a_self_signed_certificate_is_refused() {
        let (url, _, requests) = https_server().await;
        assert_eq!(
            login(&url, None).await.unwrap_err(),
            AppError::UntrustedCertificate
        );
        assert_eq!(*requests.lock().unwrap(), 0);
    }

    #[tokio::test]
    async fn probe_refuses_plain_http_and_reports_unreachable_servers() {
        assert_eq!(
            probe("http://127.0.0.1:1").await.unwrap_err(),
            AppError::InsecureUrl
        );
        assert!(matches!(
            probe("https://127.0.0.1:1").await,
            Err(AppError::Network(_))
        ));
    }
}
