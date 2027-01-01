//! `PostgreSQL` 연결에 공통 TLS 정책(`SslMode::Require` + `native-tls` 인증서 체인·호스트명/SAN 검증 + 선택적 CA 인증서)을 적용하는 헬퍼입니다.
//!
//! `rust-postgres`의 `SslMode`에는 `VerifyFull` 변형이 없으며, `MakeTlsConnector::new(TlsConnector)`와 결합된
//! `SslMode::Require`가 기본적으로 인증서 체인 검증과 호스트명/SAN 검증(`VerifyFull` 동등)을 모두 강제합니다.

use std::{env, error::Error as StdError, net::IpAddr, time::Duration};

use native_tls::{Certificate, TlsConnector};
use postgres::{
    Client, Config, NoTls,
    config::{Host, SslMode},
};
use postgres_native_tls::MakeTlsConnector;
use thiserror::Error;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const ALLOW_INSECURE_LOOPBACK_ENV: &str = "KNOWLEDGEOS_POSTGRES_ALLOW_INSECURE_LOOPBACK";

#[derive(Debug, Error)]
pub enum PgConnectError {
    #[error("invalid PostgreSQL connection string")]
    InvalidConfig,
    #[error("failed to load PostgreSQL CA certificate")]
    InvalidCaCertificate,
    #[error("failed to initialize PostgreSQL TLS connector")]
    TlsInit,
    #[error("PostgreSQL connection failed: {0}")]
    Connect(String),
}

/// TLS 검증을 강제(`SslMode::Require`)하여 `PostgreSQL`에 연결합니다.
///
/// `ca_env_vars` 중 설정된 첫 번째 환경 변수에서 PEM 루트 CA를 읽어 신뢰 저장소에 추가합니다.
///
/// # Errors
///
/// 연결 문자열·CA 인증서·TLS 초기화·네트워크 연결에 실패하면 [`PgConnectError`]를 반환합니다.
pub fn connect_tls_required(url: &str, ca_env_vars: &[&str]) -> Result<Client, PgConnectError> {
    let mut config: Config = url.parse().map_err(|_| PgConnectError::InvalidConfig)?;
    config.ssl_mode(SslMode::Require);
    config.connect_timeout(CONNECT_TIMEOUT);
    let tls = build_tls_connector(ca_env_vars)?;
    config
        .connect(MakeTlsConnector::new(tls))
        .map_err(|err| PgConnectError::Connect(format_pg_connect_error(&err)))
}

/// 호스팅 계정·세션·감사 저장소(`PgAuthStore`)용 `PostgreSQL` 연결을 생성합니다.
///
/// 기본적으로 모든 호스트에 `SslMode::Require` TLS + `KNOWLEDGEOS_ACCOUNTS_POSTGRES_CA_FILE` 검증을 강제합니다.
/// 로컬 개발/통합 테스트에서 루프백 전용 `PostgreSQL`에 연결할 때만
/// `KNOWLEDGEOS_POSTGRES_ALLOW_INSECURE_LOOPBACK=1`로 평문 연결을 명시적으로 허용합니다.
///
/// # Errors
///
/// 연결 문자열·CA 인증서·TLS 초기화·네트워크 연결에 실패하면 [`PgConnectError`]를 반환합니다.
pub fn connect_accounts_postgres(url: &str) -> Result<Client, PgConnectError> {
    let mut config: Config = url.parse().map_err(|_| PgConnectError::InvalidConfig)?;
    config.connect_timeout(CONNECT_TIMEOUT);

    let allow_insecure_loopback = matches!(
        env::var(ALLOW_INSECURE_LOOPBACK_ENV)
            .ok()
            .as_deref()
            .map(str::trim),
        Some("1" | "true" | "TRUE")
    );
    if allow_insecure_loopback && is_loopback_only_pg(&config) {
        return config
            .connect(NoTls)
            .map_err(|err| PgConnectError::Connect(err.to_string()));
    }

    config.ssl_mode(SslMode::Require);
    let tls = build_tls_connector(&[
        "KNOWLEDGEOS_ACCOUNTS_POSTGRES_CA_FILE",
        "KNOWLEDGEOS_POSTGRES_CA_FILE",
    ])?;
    config
        .connect(MakeTlsConnector::new(tls))
        .map_err(|err| PgConnectError::Connect(format_pg_connect_error(&err)))
}

/// `PgObjectStorage`용 `PostgreSQL` 연결을 생성합니다.
///
/// 기본적으로 모든 호스트에 `SslMode::Require` TLS를 강제합니다. 로컬 개발/통합 테스트에서
/// 루프백(`127.0.0.1`, `::1`, `localhost`) 전용 `PostgreSQL`에 연결할 때만
/// `KNOWLEDGEOS_POSTGRES_ALLOW_INSECURE_LOOPBACK=1`로 평문 연결을 명시적으로 허용할 수 있습니다.
///
/// # Errors
///
/// 연결 문자열·CA 인증서·TLS 초기화·네트워크 연결에 실패하면 [`PgConnectError`]를 반환합니다.
pub fn connect_object_postgres(url: &str) -> Result<Client, PgConnectError> {
    let mut config: Config = url.parse().map_err(|_| PgConnectError::InvalidConfig)?;
    config.connect_timeout(CONNECT_TIMEOUT);

    let allow_insecure_loopback = matches!(
        env::var(ALLOW_INSECURE_LOOPBACK_ENV)
            .ok()
            .as_deref()
            .map(str::trim),
        Some("1" | "true" | "TRUE")
    );
    if allow_insecure_loopback && is_loopback_only_pg(&config) {
        return config
            .connect(NoTls)
            .map_err(|err| PgConnectError::Connect(err.to_string()));
    }

    config.ssl_mode(SslMode::Require);
    let tls = build_tls_connector(&[
        "KNOWLEDGEOS_POSTGRES_CA_FILE",
        "KNOWLEDGEOS_ACCOUNTS_POSTGRES_CA_FILE",
    ])?;
    config
        .connect(MakeTlsConnector::new(tls))
        .map_err(|err| PgConnectError::Connect(format_pg_connect_error(&err)))
}

fn format_pg_connect_error(err: &postgres::Error) -> String {
    let mut out = err.to_string();
    let mut source = err.source();
    while let Some(cause) = source {
        out.push_str(": ");
        out.push_str(&cause.to_string());
        source = cause.source();
    }
    out
}

fn build_tls_connector(ca_env_vars: &[&str]) -> Result<TlsConnector, PgConnectError> {
    let mut builder = TlsConnector::builder();
    // 인증서 체인 및 호스트명/SAN 검증(VerifyFull 동등)을 명시적으로 강제합니다.
    builder.danger_accept_invalid_certs(false);
    builder.danger_accept_invalid_hostnames(false);
    for env_name in ca_env_vars {
        if let Some(path) = env::var_os(env_name).filter(|v| !v.is_empty()) {
            let pem = std::fs::read(path).map_err(|_| PgConnectError::InvalidCaCertificate)?;
            let cert =
                Certificate::from_pem(&pem).map_err(|_| PgConnectError::InvalidCaCertificate)?;
            builder.add_root_certificate(cert);
            break;
        }
    }
    builder.build().map_err(|_| PgConnectError::TlsInit)
}

#[must_use]
pub(crate) fn is_loopback_only_pg(config: &Config) -> bool {
    let hosts = config.get_hosts();
    if hosts.is_empty() {
        return false;
    }
    hosts.iter().all(|host| match host {
        Host::Tcp(name) => {
            name.eq_ignore_ascii_case("localhost")
                || name.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
        }
        #[cfg(unix)]
        Host::Unix(_) => true,
    })
}

#[cfg(test)]
mod tests {
    use postgres::Config;

    use super::is_loopback_only_pg;

    #[test]
    fn loopback_detection_accepts_only_local_hosts() {
        for url in [
            "postgres://user:pass@127.0.0.1:5432/db",
            "postgres://user:pass@localhost:5432/db",
            "postgres://user:pass@[::1]:5432/db",
        ] {
            let cfg: Config = url.parse().expect("valid url");
            assert!(is_loopback_only_pg(&cfg), "{url}");
        }
        for url in [
            "postgres://user:pass@10.0.0.5:5432/db",
            "postgres://user:pass@db.example.com:5432/db",
            "postgres://user:pass@localhost.evil:5432/db",
            "postgres://user:pass@127.0.0.1,10.0.0.5/db",
        ] {
            let cfg: Config = url.parse().expect("valid url");
            assert!(!is_loopback_only_pg(&cfg), "{url}");
        }
    }
}
