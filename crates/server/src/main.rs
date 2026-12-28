//! `wyrmlink-server` serves, `wyrmlink-server gesund` asks whether it does.
//! Settings come from the environment, see .env.example.
use anyhow::{Context, Result, ensure};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;
use wyrmlink_server::{Settings, router};

fn setting(name: &str) -> String {
    std::env::var(name).unwrap_or_default().trim().to_owned()
}
#[tokio::main]
async fn main() -> Result<()> {
    if std::env::args().nth(1).as_deref() == Some("gesund") {
        let mut s = TcpStream::connect(("127.0.0.1", 8080))?;
        s.set_read_timeout(Some(Duration::from_secs(3)))?;
        s.write_all(b"GET /gesund HTTP/1.0\r\n\r\n")?;
        let mut a = [0; 12];
        s.read_exact(&mut a)?;
        ensure!(a.ends_with(b"200"), "antwortet nicht richtig");
        return Ok(());
    }
    let port = setting("WYRMLINK_RELAY_PORT");
    let settings = Settings {
        access: setting("WYRMLINK_KENNWORT"),
        proxy: setting("WYRMLINK_PROXY") == "1",
        relay_name: setting("WYRMLINK_RELAY_NAME"),
        relay_port: if port.is_empty() { 8443 } else { port.parse()? },
        ..Default::default()
    };
    ensure!(
        settings.access.chars().count() >= 12,
        "WYRMLINK_KENNWORT braucht mindestens 12 Zeichen"
    );
    let door = tokio::net::TcpListener::bind("[::]:8080")
        .await
        .context("Port 8080 ist belegt")?;
    let (router, relay) = router(settings, "[::]:8443".parse()?)?;
    println!("WyrmLink · bereit, Relay auf UDP {}", relay.port());
    let service = router.into_make_service_with_connect_info::<SocketAddr>();
    tokio::select! {
        r = axum::serve(door, service) => r?,
        _ = stopped() => (),
    }
    Ok(())
}
async fn stopped() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut end) = signal(SignalKind::terminate()) {
            tokio::select! { _ = end.recv() => (), _ = tokio::signal::ctrl_c() => () }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}
