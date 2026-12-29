//! `PostgreSQL` 연결에 공통 TLS 정책(`verify-full` 동등: `SslMode::Require` + `native-tls` 인증서 체인·호스트명/SAN 검증 + CA 인증서)을 적용하는 헬퍼입니다.
//!
//! `rust-postgres`의 `SslMode`에는 `VerifyFull` 변형이 없고 연결 문자열 파서도 `sslmode=verify-full`을 직접 거부합니다.
//! 이 모듈은 표준 `sslmode=verify-full`(및 기존 `sslmode=require`)을 수용한 뒤 `MakeTlsConnector::new(TlsConnector)`로
//! 인증서 체인과 호스트명/SAN 검증(`verify-full` 동등)을 항상 강제합니다.

use std::{borrow::Cow, env, net::IpAddr, time::Duration};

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

/// 호스팅 계정·세션·감사 저장소(`PgAuthStore`)용 `PostgreSQL` 연결을 생성합니다.
///
/// 기본적으로 모든 호스트에 `verify-full` 동등 TLS(`SslMode::Require` + 인증서 체인·SAN 검증)와
/// `KNOWLEDGEOS_ACCOUNTS_POSTGRES_CA_FILE` 검증을 강제합니다.
/// 로컬 개발/통합 테스트에서 루프백 전용 `PostgreSQL`에 연결할 때만(연결 문자열에 `sslmode=require`/`verify-full`이
/// 명시되지 않은 경우) `KNOWLEDGEOS_POSTGRES_ALLOW_INSECURE_LOOPBACK=1`로 평문 연결을 명시적으로 허용합니다.
///
/// # Errors
///
/// 연결 문자열·CA 인증서·TLS 초기화·네트워크 연결에 실패하면 [`PgConnectError`]를 반환합니다.
pub fn connect_accounts_postgres(url: &str) -> Result<Client, PgConnectError> {
    connect_postgres(
        url,
        &[
            "KNOWLEDGEOS_ACCOUNTS_POSTGRES_CA_FILE",
            "KNOWLEDGEOS_POSTGRES_CA_FILE",
        ],
    )
}

/// `PgObjectStorage`용 `PostgreSQL` 연결을 생성합니다.
///
/// 기본적으로 모든 호스트에 `verify-full` 동등 TLS를 강제합니다. 로컬 개발/통합 테스트에서
/// 루프백(`127.0.0.1`, `::1`, `localhost`) 전용 `PostgreSQL`에 연결할 때만(연결 문자열에 `sslmode=require`/`verify-full`이
/// 명시되지 않은 경우) `KNOWLEDGEOS_POSTGRES_ALLOW_INSECURE_LOOPBACK=1`로 평문 연결을 명시적으로 허용할 수 있습니다.
///
/// # Errors
///
/// 연결 문자열·CA 인증서·TLS 초기화·네트워크 연결에 실패하면 [`PgConnectError`]를 반환합니다.
pub fn connect_object_postgres(url: &str) -> Result<Client, PgConnectError> {
    connect_postgres(
        url,
        &[
            "KNOWLEDGEOS_POSTGRES_CA_FILE",
            "KNOWLEDGEOS_ACCOUNTS_POSTGRES_CA_FILE",
        ],
    )
}

fn connect_postgres(url: &str, ca_env_vars: &[&str]) -> Result<Client, PgConnectError> {
    let mut config = parse_pg_config(url)?;
    config.connect_timeout(CONNECT_TIMEOUT);

    let allow_insecure_loopback = matches!(
        env::var(ALLOW_INSECURE_LOOPBACK_ENV)
            .ok()
            .as_deref()
            .map(str::trim),
        Some("1" | "true" | "TRUE")
    );
    if config.get_ssl_mode() != SslMode::Require
        && allow_insecure_loopback
        && is_loopback_only_pg(&config)
    {
        return config
            .connect(NoTls)
            .map_err(|err| PgConnectError::Connect(err.to_string()));
    }

    config.ssl_mode(SslMode::Require);
    let tls = build_tls_connector(ca_env_vars)?;
    config
        .connect(MakeTlsConnector::new(tls))
        .map_err(|err| PgConnectError::Connect(err.to_string()))
}

fn parse_pg_config(url: &str) -> Result<Config, PgConnectError> {
    let normalized = normalize_verify_full_sslmode(url);
    normalized
        .as_ref()
        .parse()
        .map_err(|_| PgConnectError::InvalidConfig)
}

fn normalize_verify_full_sslmode(url: &str) -> Cow<'_, str> {
    if url.starts_with("postgres://") || url.starts_with("postgresql://") {
        let Some((before_query, query_and_fragment)) = url.split_once('?') else {
            return Cow::Borrowed(url);
        };
        let (query, fragment) = match query_and_fragment.split_once('#') {
            Some((q, f)) => (q, Some(f)),
            None => (query_and_fragment, None),
        };
        let mut changed = false;
        let rewritten_query: Vec<&str> = query
            .split('&')
            .map(|pair| {
                if pair == "sslmode=verify-full" {
                    changed = true;
                    "sslmode=require"
                } else {
                    pair
                }
            })
            .collect();
        if !changed {
            return Cow::Borrowed(url);
        }
        let mut out = String::with_capacity(url.len());
        out.push_str(before_query);
        out.push('?');
        out.push_str(&rewritten_query.join("&"));
        if let Some(fragment) = fragment {
            out.push('#');
            out.push_str(fragment);
        }
        return Cow::Owned(out);
    }

    // libpq key=value 형식: 작은따옴표로 감싼 비밀번호 등은 건드리지 않고 단독 sslmode=verify-full만 치환합니다.
    let bytes = url.as_bytes();
    let mut out = String::with_capacity(url.len());
    let mut i = 0;
    let mut in_quotes = false;
    let mut changed = false;
    while i < bytes.len() {
        let b = bytes[i];
        if in_quotes {
            if b == b'\\' && i + 1 < bytes.len() {
                out.push_str(&url[i..i + 2]);
                i += 2;
                continue;
            }
            if b == b'\'' {
                in_quotes = false;
            }
            let ch = url[i..].chars().next().expect("valid utf-8 boundary");
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        if b == b'\'' {
            in_quotes = true;
            out.push('\'');
            i += 1;
            continue;
        }
        let at_token_start = i == 0 || bytes[i - 1].is_ascii_whitespace();
        let needle = "sslmode=verify-full";
        if at_token_start && url[i..].starts_with(needle) {
            let after = i + needle.len();
            if after == bytes.len() || bytes[after].is_ascii_whitespace() {
                out.push_str("sslmode=require");
                i = after;
                changed = true;
                continue;
            }
        }
        let ch = url[i..].chars().next().expect("valid utf-8 boundary");
        out.push(ch);
        i += ch.len_utf8();
    }
    if changed {
        Cow::Owned(out)
    } else {
        Cow::Borrowed(url)
    }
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
    use postgres::{Config, config::SslMode};

    use super::{PgConnectError, is_loopback_only_pg, parse_pg_config};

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

    #[test]
    fn parse_pg_config_accepts_verify_full_and_preserves_password_values() {
        for url in [
            "postgresql://knowledgeos_runtime:secret@postgres-main.data.svc.cluster.local:5432/knowledgeos?sslmode=verify-full",
            "postgres://user:pass@pg.internal:5432/db?hostaddr=10.43.0.10&sslmode=verify-full",
            "postgresql://user:pass@pg.internal:5432/db?sslmode=require",
            "host=pg.internal port=5432 dbname=knowledgeos user=knowledgeos_runtime sslmode=verify-full",
        ] {
            let cfg = parse_pg_config(url).expect("verify-full/require url must parse");
            assert_eq!(cfg.get_ssl_mode(), SslMode::Require, "{url}");
        }

        let kv = parse_pg_config(
            "host=pg.internal dbname=knowledgeos user=u password='sslmode=verify-full' sslmode=verify-full",
        )
        .expect("quoted password with verify-full must parse");
        assert_eq!(kv.get_ssl_mode(), SslMode::Require);
        assert_eq!(kv.get_password(), Some(b"sslmode=verify-full".as_slice()));

        assert!(matches!(
            parse_pg_config("postgresql://u:p@pg.internal:5432/db?sslmode=verify-ca"),
            Err(PgConnectError::InvalidConfig)
        ));
        assert!(matches!(
            parse_pg_config("postgresql://u:p@pg.internal:5432/db?sslmode=bogus"),
            Err(PgConnectError::InvalidConfig)
        ));
    }
}
