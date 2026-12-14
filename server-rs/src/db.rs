//! The Postgres pool, and the schema. The schema and its versions are the Node server's, so
//! either server can open the other's database.

use std::sync::{Arc, LazyLock};
use std::time::Duration;

use deadpool_postgres::{Manager, ManagerConfig, Object, Pool, RecyclingMethod};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{ring, verify_tls12_signature, verify_tls13_signature, CryptoProvider};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme};
use tokio_postgres::config::SslMode;
use tokio_postgres::types::Type;
use tokio_postgres_rustls::MakeRustlsConnect;
use url::Url;

use crate::config::CONFIG;
use crate::http::Fail;

const MIGRATE_LOCK: i64 = 7417;
const READY_TRIES: usize = 60;
const POOL_SIZE: usize = 12;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Tls {
    Off,
    /// The server's certificate is checked.
    Checked,
    /// `sslmode=no-verify`: encrypted, to whoever answers.
    Unchecked,
}

/// The settings in a DATABASE_URL, with the `sslmode` values the Node server's library knows.
fn settings(raw: &str) -> Result<(tokio_postgres::Config, Tls), String> {
    let mut tls = Tls::Off;
    let mut plain = raw.to_string();
    if let Ok(mut url) = Url::parse(raw) {
        let mut kept: Vec<(String, String)> = Vec::new();
        for (key, value) in url.query_pairs() {
            match (key.as_ref(), value.as_ref()) {
                ("sslmode", "disable") => tls = Tls::Off,
                ("sslmode", "no-verify") => tls = Tls::Unchecked,
                ("sslmode", "prefer" | "require" | "verify-ca" | "verify-full") | ("ssl", "true" | "1") => tls = Tls::Checked,
                ("application_name" | "options" | "host" | "connect_timeout", _) => kept.push((key.into_owned(), value.into_owned())),
                _ => {}
            }
        }
        url.set_query(None);
        if !kept.is_empty() {
            url.query_pairs_mut().extend_pairs(kept);
            // The driver reads %20 as a space, and + as a plus. A plus of its own is %2B by now.
            let query = url.query().unwrap_or("").replace('+', "%20");
            url.set_query(Some(&query));
        }
        plain = url.to_string();
    }
    let mut config: tokio_postgres::Config = plain.parse().map_err(|e| format!("DATABASE_URL cannot be read: {e}"))?;
    config.ssl_mode(if tls == Tls::Off { SslMode::Disable } else { SslMode::Require });
    if config.get_connect_timeout().is_none() {
        config.connect_timeout(Duration::from_secs(10));
    }
    Ok((config, tls))
}

#[derive(Debug)]
struct Anybody(Arc<CryptoProvider>);

impl ServerCertVerifier for Anybody {
    fn verify_server_cert(&self, _: &CertificateDer, _: &[CertificateDer], _: &ServerName, _: &[u8], _: UnixTime) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(&self, message: &[u8], cert: &CertificateDer, dss: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }
    fn verify_tls13_signature(&self, message: &[u8], cert: &CertificateDer, dss: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

// `ring` has no post-quantum key exchange, which the newer provider, with its C build, does.
#[allow(deprecated)]
fn connector(tls: Tls) -> MakeRustlsConnect {
    let provider = Arc::new(ring::default_provider());
    let builder = ClientConfig::builder_with_provider(provider.clone()).with_safe_default_protocol_versions().expect("TLS 1.2 and 1.3");
    let config = if tls == Tls::Unchecked {
        builder.dangerous().with_custom_certificate_verifier(Arc::new(Anybody(provider))).with_no_client_auth()
    } else {
        let mut roots = RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        builder.with_root_certificates(roots).with_no_client_auth()
    };
    MakeRustlsConnect::new(config)
}

static POOL: LazyLock<Pool> = LazyLock::new(|| {
    let (config, tls) = settings(&CONFIG.database_url).unwrap_or_else(|err| {
        eprintln!("[nook] {err}");
        std::process::exit(1);
    });
    let manager = Manager::from_config(config, connector(tls), ManagerConfig { recycling_method: RecyclingMethod::Fast });
    Pool::builder(manager).max_size(POOL_SIZE).build().expect("the database pool starts")
});

pub async fn db() -> Result<Object, Fail> {
    Ok(POOL.get().await?)
}

pub fn close() {
    POOL.close();
}

const MIGRATIONS: [&str; 5] = [
    "
  create table rooms (
    room        text primary key,
    token_hash  bytea,
    bytes       bigint not null default 0,
    created_at  timestamptz not null default now()
  );
  create sequence rooms_change_seq;
  alter table rooms add column change bigint not null default nextval('rooms_change_seq');

  create table lines (
    seq     bigserial primary key,
    room    text not null references rooms (room) on delete cascade,
    hash    bytea not null,
    body    text not null,
    origin  text not null default '',
    at      timestamptz not null default now(),
    unique (room, hash)
  );
  create index lines_room_seq on lines (room, seq);

  create sequence people_change_seq;
  create table people (
    id          text primary key,
    token_hash  bytea not null,
    blob        text,
    updated     bigint not null default 0,
    change      bigint not null default nextval('people_change_seq')
  );
  create index people_change on people (change);

  create table peers (
    peer          text primary key,
    lines_after   bigint not null default 0,
    rooms_after   bigint not null default 0,
    people_after  bigint not null default 0,
    seen          timestamptz
  );
  ",
    "
  create sequence files_change_seq;
  create table files (
    room        text not null references rooms (room) on delete cascade,
    id          text not null,
    size        bigint not null,
    created_at  timestamptz not null default now(),
    change      bigint not null default nextval('files_change_seq'),
    primary key (room, id)
  );
  create index files_change on files (change);
  alter table peers add column files_after bigint not null default 0;
  ",
    "
  create table gif_cache (
    term  text primary key,
    body  jsonb not null,
    at    timestamptz not null default now()
  );
  ",
    "
  create table push_key (
    id  int primary key,
    d   text not null
  );
  ",
    "
  create table vaults (
    id          text primary key,
    token_hash  bytea not null,
    blob        text not null,
    updated     bigint not null default 0
  );
  ",
];

async fn migrate_with(client: &mut Object) -> Result<(), Fail> {
    client
        .batch_execute("create table if not exists schema_version (version int primary key, applied_at timestamptz not null default now())")
        .await?;
    let rows = client.query_typed("select coalesce(max(version), 0) as v from schema_version", &[]).await?;
    let held = rows.first().map(|r| r.get::<_, i32>(0)).unwrap_or(0).max(0) as usize;
    for (v, sql) in MIGRATIONS.iter().enumerate().skip(held) {
        let version = v as i32 + 1;
        let tx = client.transaction().await?;
        tx.batch_execute(sql).await?;
        tx.query_typed("insert into schema_version (version) values ($1)", &[(&version, Type::INT4)]).await?;
        tx.commit().await?;
        println!("[nook] database schema at version {version}");
    }
    Ok(())
}

pub async fn migrate() -> Result<(), Fail> {
    let mut client = db().await?;
    client.batch_execute(&format!("select pg_advisory_lock({MIGRATE_LOCK})")).await?;
    let done = migrate_with(&mut client).await;
    let _ = client.batch_execute(&format!("select pg_advisory_unlock({MIGRATE_LOCK})")).await;
    done
}

/// Waits for the database, which often starts beside this server and takes longer.
pub async fn ready() -> Result<(), Fail> {
    for tried in 1.. {
        let asked = async { Ok::<_, Fail>(db().await?.batch_execute("select 1").await?) }.await;
        match asked {
            Err(err) if tried >= READY_TRIES => return Err(err),
            Err(_) => tokio::time::sleep(Duration::from_secs(1)).await,
            Ok(()) => return Ok(()),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_database_address_is_read_as_before() {
        let (config, tls) = settings("postgres://nook:p%40ss@db:5432/nook").unwrap();
        assert_eq!(tls, Tls::Off);
        assert_eq!(config.get_password(), Some(&b"p@ss"[..]));
        assert_eq!(config.get_dbname(), Some("nook"));
        assert_eq!(settings("postgres://a:b@c/d?sslmode=require").unwrap().1, Tls::Checked);
        assert_eq!(settings("postgres://a:b@c/d?sslmode=no-verify&unknown=1").unwrap().1, Tls::Unchecked);
        let (config, _) = settings("postgres://a:b@c/d?application_name=x").unwrap();
        assert_eq!(config.get_application_name(), Some("x"));
    }
}
