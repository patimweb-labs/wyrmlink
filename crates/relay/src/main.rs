//! `wyrmlink-relay start` serves the relay, `testzertifikat ORDNER` makes a
//! certificate for tests. Settings come from the environment, see .env.example.
use anyhow::{Context, Result, bail};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
use std::path::Path;
use wyrmlink_relay::{Ticket, start};

fn setting(name: &str, otherwise: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| otherwise.into())
}
#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["start"] => serve().await,
        ["testzertifikat", folder] => certificate(Path::new(folder)),
        _ => bail!("Aufruf: wyrmlink-relay start | testzertifikat ORDNER"),
    }
}
async fn serve() -> Result<()> {
    let chain =
        CertificateDer::pem_file_iter(setting("WYRMLINK_ZERTIFIKAT", "/daten/zertifikat.pem"))
            .context("Zertifikat")?
            .collect::<Result<Vec<_>, _>>()?;
    let key = PrivateKeyDer::from_pem_file(setting("WYRMLINK_SCHLUESSEL", "/daten/zertifikat.key"))
        .context("Schlüssel des Zertifikats")?;
    let tickets = std::fs::read(setting(
        "WYRMLINK_BERECHTIGUNGEN",
        "/daten/berechtigungen.json",
    ))
    .context("Berechtigungen")?;
    let tickets: Vec<Ticket> = serde_json::from_slice(&tickets).context("Berechtigungen")?;
    let listen = setting("WYRMLINK_ADRESSE", "[::]:8443")
        .parse()
        .context("Adresse")?;
    let relay = start(listen, chain, key, tickets)?;
    println!("WyrmLink · Relay auf UDP {}", relay.address);
    stopped().await?;
    relay.close();
    relay.wait().await;
    Ok(())
}
async fn stopped() -> Result<()> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut end = signal(SignalKind::terminate())?;
        tokio::select! {
            _ = end.recv() => (),
            r = tokio::signal::ctrl_c() => r?,
        }
    }
    #[cfg(not(unix))]
    tokio::signal::ctrl_c().await?;
    Ok(())
}
fn certificate(folder: &Path) -> Result<()> {
    let made = rcgen::generate_simple_self_signed(["relay.test".into()])?;
    std::fs::write(folder.join("zertifikat.pem"), made.cert.pem())?;
    std::fs::write(folder.join("zertifikat.key"), made.key_pair.serialize_pem())?;
    Ok(())
}
