//! TLS to PostgreSQL: which connector each `sslmode` makes, what each one verifies of the
//! server's certificate (with certificates made up here), and, against servers, that
//! `require` refuses a server without TLS. The handshake with a real TLS server needs
//! `scripts/postgres-tls-test.sh` (CI runs it; a developer's machine skips the test without it).

use std::sync::Arc;
use std::time::{Duration, Instant};

use rcgen::{BasicConstraints, CertificateParams, CertifiedIssuer, IsCa, KeyPair};
use rustls::RootCertStore;
use rustls::client::danger::ServerCertVerifier;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};

use super::super::connect::{Mode, Tls, Verify};
use super::super::tls::{Connector, connector, verifier};
use super::super::{Postgres, StoreError};
use super::server::{TestDb, server_required};

fn tls(mode: Mode, root_cert: Option<&std::path::Path>) -> Tls {
    Tls {
        mode,
        root_cert: root_cert.map(Into::into),
    }
}

/// A certificate authority of its own and a server certificate it signed for `db.example`.
struct Pki {
    ca: CertificateDer<'static>,
    ca_pem: String,
    server: CertificateDer<'static>,
}

fn pki() -> Pki {
    let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let ca = CertifiedIssuer::self_signed(params, KeyPair::generate().unwrap()).unwrap();
    let key = KeyPair::generate().unwrap();
    let server = CertificateParams::new(vec!["db.example".to_string()])
        .unwrap()
        .signed_by(&key, &ca)
        .unwrap();
    Pki {
        ca: ca.der().clone(),
        ca_pem: ca.pem(),
        server: server.der().clone(),
    }
}

fn roots(ca: &CertificateDer<'static>) -> RootCertStore {
    let mut roots = RootCertStore::empty();
    roots.add(ca.clone()).unwrap();
    roots
}

fn accepts(v: &Arc<dyn ServerCertVerifier>, cert: &CertificateDer<'_>, host: &str) -> bool {
    let name = ServerName::try_from(host.to_string()).unwrap();
    v.verify_server_cert(cert, &[], &name, &[], UnixTime::now())
        .is_ok()
}

#[test]
fn each_verification_checks_what_its_sslmode_promises() {
    let ours = pki();
    let stranger = pki();

    let full = verifier(Verify::Full, roots(&ours.ca)).unwrap();
    assert!(accepts(&full, &ours.server, "db.example"));
    assert!(!accepts(&full, &ours.server, "other.example"), "the name");
    assert!(!accepts(&full, &stranger.server, "db.example"), "the chain");

    let chain = verifier(Verify::Chain, roots(&ours.ca)).unwrap();
    assert!(accepts(&chain, &ours.server, "db.example"));
    assert!(
        accepts(&chain, &ours.server, "other.example"),
        "no name check"
    );
    assert!(
        !accepts(&chain, &stranger.server, "db.example"),
        "the chain"
    );

    let nothing = verifier(Verify::Nothing, roots(&ours.ca)).unwrap();
    assert!(accepts(&nothing, &stranger.server, "other.example"));
}

#[test]
fn the_connector_follows_the_sslmode() {
    assert!(matches!(
        connector(&tls(Mode::Disable, None)),
        Ok(Connector::Plain)
    ));
    for mode in [
        Mode::Prefer,
        Mode::Require,
        Mode::VerifyCa,
        Mode::VerifyFull,
    ] {
        assert!(
            matches!(connector(&tls(mode, None)), Ok(Connector::Rustls(_))),
            "{mode:?}: TLS, with the built-in roots when it verifies"
        );
    }
}

#[test]
fn the_root_certificate_file_is_read() {
    let dir = tempfile::tempdir().unwrap();
    let good = dir.path().join("root.crt");
    std::fs::write(&good, pki().ca_pem).unwrap();
    assert!(matches!(
        connector(&tls(Mode::VerifyFull, Some(&good))),
        Ok(Connector::Rustls(_))
    ));

    let missing = dir.path().join("missing.crt");
    let err = connector(&tls(Mode::VerifyFull, Some(&missing)))
        .err()
        .unwrap();
    assert!(
        err.contains("sslrootcert") && err.contains("missing.crt"),
        "{err}"
    );

    let empty = dir.path().join("empty.crt");
    std::fs::write(&empty, "not a certificate\n").unwrap();
    let err = connector(&tls(Mode::VerifyCa, Some(&empty))).err().unwrap();
    assert!(err.contains("no certificate"), "{err}");

    let err = Postgres::open(&format!(
        "postgres://127.0.0.1:1/bus?sslmode=verify-full&sslrootcert={}",
        missing.display()
    ))
    .err()
    .unwrap();
    assert!(matches!(err, StoreError::PostgresConnect(_)), "{err:?}");
}

/// The test server of CI has no TLS: `require` must fail there rather than go on in plain
/// text, and `prefer` falls back to plain text.
#[test]
fn require_refuses_a_server_without_tls_and_prefer_falls_back() {
    let Some(db) = TestDb::new() else { return };
    let url = db.url();
    let err = Postgres::open(&format!("{url}&sslmode=require"))
        .err()
        .unwrap();
    assert!(matches!(err, StoreError::PostgresConnect(_)), "{err:?}");
    assert!(err.to_string().contains("TLS"), "{err}");
    let pg = Postgres::open(&format!("{url}&sslmode=prefer")).unwrap();
    pg.ping().unwrap();
}

/// Opens `url`, waiting while the bus of the step before still holds the lock.
fn open(url: &str) -> Result<Postgres, StoreError> {
    let start = Instant::now();
    loop {
        match Postgres::open(url) {
            Err(StoreError::PostgresLocked) if start.elapsed() < Duration::from_secs(5) => {
                std::thread::sleep(Duration::from_millis(50));
            }
            other => return other,
        }
    }
}

fn encrypted(pg: &Postgres) -> bool {
    pg.conn()
        .call(|c| {
            let row = c.query_one(
                "SELECT ssl FROM pg_stat_ssl WHERE pid = pg_backend_pid()",
                &[],
            )?;
            Ok(row.get(0))
        })
        .unwrap()
}

/// The handshake with a PostgreSQL server that has TLS on, with a certificate for `localhost`
/// from a throwaway authority. `CHAPPE_TEST_POSTGRES_TLS_URL` names the server by
/// `localhost`, `CHAPPE_TEST_POSTGRES_TLS_ROOT` is the authority's certificate;
/// `scripts/postgres-tls-test.sh` sets both up. Skipped on a developer's machine when they
/// are not set, but a failure in CI on Linux, where the workflow starts that server.
#[test]
fn a_tls_server_is_reached_and_verified() {
    let (Ok(base), Ok(root)) = (
        std::env::var("CHAPPE_TEST_POSTGRES_TLS_URL"),
        std::env::var("CHAPPE_TEST_POSTGRES_TLS_ROOT"),
    ) else {
        let ci = std::env::var("CI").ok();
        assert!(
            !server_required(cfg!(target_os = "linux"), ci.as_deref()),
            "CHAPPE_TEST_POSTGRES_TLS_URL and CHAPPE_TEST_POSTGRES_TLS_ROOT are not set: in CI \
             the TLS handshake test must run, not be skipped (see .github/actions/postgres-tls)"
        );
        eprintln!("skipped: the TLS handshake test runs only with CHAPPE_TEST_POSTGRES_TLS_URL");
        return;
    };
    assert!(base.contains("localhost"), "name the server by localhost");
    let sep = if base.contains('?') { '&' } else { '?' };
    let with = |params: &str| format!("{base}{sep}{params}");
    let root = format!("sslrootcert={root}");

    for params in [
        "sslmode=prefer".to_string(),
        "sslmode=require".to_string(),
        format!("sslmode=verify-ca&{root}"),
        format!("sslmode=verify-full&{root}"),
    ] {
        let pg = open(&with(&params)).unwrap_or_else(|e| panic!("{params}: {e}"));
        assert!(encrypted(&pg), "{params}");
    }

    let err = open(&with("sslmode=verify-full")).err().unwrap();
    assert!(
        err.to_string().contains("certificate"),
        "an authority the built-in roots do not know: {err}"
    );
    let by_address = |params: &str| with(params).replace("localhost", "127.0.0.1");
    let err = open(&by_address(&format!("sslmode=verify-full&{root}")))
        .err()
        .unwrap();
    assert!(err.to_string().contains("certificate"), "the name: {err}");
    let pg = open(&by_address(&format!("sslmode=verify-ca&{root}"))).unwrap();
    assert!(encrypted(&pg), "verify-ca does not check the name");
}
