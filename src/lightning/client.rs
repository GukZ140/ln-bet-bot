use anyhow::{Context, Result};
use http::Uri;
use std::fs;
use std::sync::Arc;
use std::task::{Context as TaskContext, Poll};
use tonic::metadata::MetadataValue;
use tonic::service::interceptor::InterceptedService;
use tonic::transport::Channel;

pub mod lnrpc {
    tonic::include_proto!("lnrpc");
}
pub mod invoicesrpc {
    tonic::include_proto!("invoicesrpc");
}
pub mod routerrpc {
    tonic::include_proto!("routerrpc");
}

/// Interceptor que inyecta el macaroon en cada petición gRPC
#[derive(Clone)]
pub struct MacaroonInterceptor {
    pub macaroon_hex: String,
}

impl tonic::service::Interceptor for MacaroonInterceptor {
    fn call(
        &mut self,
        mut req: tonic::Request<()>,
    ) -> std::result::Result<tonic::Request<()>, tonic::Status> {
        let val: MetadataValue<tonic::metadata::Ascii> = self
            .macaroon_hex
            .parse()
            .map_err(|_| tonic::Status::unauthenticated("macaroon inválido"))?;
        req.metadata_mut().insert("macaroon", val);
        Ok(req)
    }
}

/// Verificador TLS permisivo para certificados autofirmados de LND/Polar
#[derive(Debug)]
struct LndCertVerifier;

impl rustls::client::danger::ServerCertVerifier for LndCertVerifier {
    fn verify_server_cert(
        &self,
        _end_entity: &rustls::pki_types::CertificateDer<'_>,
        _intermediates: &[rustls::pki_types::CertificateDer<'_>],
        _server_name: &rustls::pki_types::ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> std::result::Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &rustls::pki_types::CertificateDer<'_>,
        _dss: &rustls::DigitallySignedStruct,
    ) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &rustls::pki_types::CertificateDer<'_>,
        _dss: &rustls::DigitallySignedStruct,
    ) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        rustls::crypto::ring::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

fn make_rustls_config() -> rustls::ClientConfig {
    rustls::ClientConfig::builder()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(LndCertVerifier))
        .with_no_client_auth()
}

/// Conector que convierte URIs http:// → https:// antes de conectar.
///
/// Esto permite usar connect_with_connector sin que tonic añada su propia
/// capa TLS, evitando el problema de doble-TLS con LND.
#[derive(Clone)]
struct ForceTlsConnector(
    hyper_rustls::HttpsConnector<hyper_util::client::legacy::connect::HttpConnector>,
);

impl tower::Service<Uri> for ForceTlsConnector {
    type Response = <hyper_rustls::HttpsConnector<
        hyper_util::client::legacy::connect::HttpConnector,
    > as tower::Service<Uri>>::Response;
    type Error = <hyper_rustls::HttpsConnector<hyper_util::client::legacy::connect::HttpConnector> as tower::Service<Uri>>::Error;
    type Future = <hyper_rustls::HttpsConnector<hyper_util::client::legacy::connect::HttpConnector> as tower::Service<Uri>>::Future;

    fn poll_ready(
        &mut self,
        cx: &mut TaskContext<'_>,
    ) -> Poll<std::result::Result<(), Self::Error>> {
        self.0.poll_ready(cx)
    }

    fn call(&mut self, uri: Uri) -> Self::Future {
        // Fuerza el esquema HTTPS — LND siempre usa TLS incluso en desarrollo
        let https_uri = Uri::builder()
            .scheme("https")
            .authority(uri.authority().cloned().unwrap())
            .path_and_query(
                uri.path_and_query()
                    .cloned()
                    .unwrap_or_else(|| http::uri::PathAndQuery::from_static("/")),
            )
            .build()
            .expect("URI https inválida");
        self.0.call(https_uri)
    }
}

type LightningChannel = InterceptedService<Channel, MacaroonInterceptor>;

#[derive(Clone)]
pub struct LndClient {
    pub lightning: lnrpc::lightning_client::LightningClient<LightningChannel>,
    pub invoices: invoicesrpc::invoices_client::InvoicesClient<LightningChannel>,
    pub router: routerrpc::router_client::RouterClient<LightningChannel>,
}

impl LndClient {
    pub async fn connect(lnd_address: &str, _cert_path: &str, macaroon_path: &str) -> Result<Self> {
        let https_connector = hyper_rustls::HttpsConnectorBuilder::new()
            .with_tls_config(make_rustls_config())
            .https_or_http()
            .enable_http2()
            .build();

        // Usamos http:// como esquema en el Endpoint para que tonic NO añada
        // su propia TLS. ForceTlsConnector convierte a https:// internamente.
        let channel = tonic::transport::Endpoint::from_shared(lnd_address.to_string())
            .context("Dirección LND inválida")?
            .connect_with_connector(ForceTlsConnector(https_connector))
            .await
            .context("No se pudo conectar al nodo LND. ¿Está Polar corriendo?")?;

        let macaroon_bytes = fs::read(macaroon_path)
            .context(format!("No se pudo leer macaroon: {}", macaroon_path))?;
        let macaroon_hex = hex::encode(&macaroon_bytes);
        let interceptor = MacaroonInterceptor { macaroon_hex };

        let lightning = lnrpc::lightning_client::LightningClient::with_interceptor(
            channel.clone(),
            interceptor.clone(),
        );
        let invoices = invoicesrpc::invoices_client::InvoicesClient::with_interceptor(
            channel.clone(),
            interceptor.clone(),
        );
        let router = routerrpc::router_client::RouterClient::with_interceptor(channel, interceptor);

        tracing::info!("Conectado al nodo LND en {}", lnd_address);
        Ok(Self {
            lightning,
            invoices,
            router,
        })
    }

    pub async fn health_check(&mut self) -> Result<String> {
        let info = self
            .lightning
            .get_info(lnrpc::GetInfoRequest {})
            .await?
            .into_inner();
        Ok(format!(
            "alias={} pubkey={} synced={}",
            info.alias, info.identity_pubkey, info.synced_to_chain
        ))
    }
}
