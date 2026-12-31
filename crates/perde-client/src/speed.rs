//! Speed measurement (`--hiz`): the same small request sent directly and through the
//! tunnel, alone and while a large transfer runs. Needs no administrator rights.

use crate::tunnel::{Tunnel, TunnelError};
use std::net::IpAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const SAMPLES: usize = 20;
const LIMIT: Duration = Duration::from_secs(20);
const SMALL_HOST: &str = "www.gstatic.com";
const LARGE_HOST: &str = "speed.cloudflare.com";

fn get(host: &str, path: &str) -> Vec<u8> {
    format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n").into_bytes()
}

async fn direct(ip: IpAddr) -> Result<(), TunnelError> {
    let mut stream = tokio::net::TcpStream::connect((ip, 80))
        .await
        .map_err(TunnelError::Io)?;
    let request = get(SMALL_HOST, "/generate_204");
    stream.write_all(&request).await.map_err(TunnelError::Io)?;
    let read = stream.read(&mut [0; 1024]).await.map_err(TunnelError::Io)?;
    if read == 0 {
        return Err(TunnelError::Closed);
    }
    Ok(())
}

async fn tunnelled(tunnel: &Tunnel, ip: IpAddr) -> Result<(), TunnelError> {
    let mut stream = tunnel.open_early(&ip.to_string(), 80).await?;
    stream.send(&get(SMALL_HOST, "/generate_204")).await?;
    let answer = stream.recv().await;
    stream.close().await;
    answer.map(|_| ()).ok_or(TunnelError::Closed)
}

/// Run `request` one after another and print the median and the slowest.
async fn measure<F>(label: &str, request: impl Fn() -> F)
where
    F: Future<Output = Result<(), TunnelError>>,
{
    let mut times = Vec::new();
    for _ in 0..SAMPLES {
        let started = Instant::now();
        if let Ok(Ok(())) = tokio::time::timeout(LIMIT, request()).await {
            times.push(started.elapsed().as_millis());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    times.sort_unstable();
    let at = |index: usize| times.get(index).copied().unwrap_or_default();
    println!(
        "{label}: median={}ms p90={}ms max={}ms ok={}/{SAMPLES}",
        at(times.len() / 2),
        at(times.len() * 9 / 10),
        at(times.len().saturating_sub(1)),
        times.len(),
    );
}

/// Download over and over, counting the bytes.
async fn download(tunnel: Arc<Tunnel>, ip: IpAddr, bytes: Arc<AtomicU64>) {
    while let Ok(mut stream) = tunnel.open_tcp(&ip.to_string(), 80).await {
        let request = get(LARGE_HOST, "/__down?bytes=90000000");
        if stream.send(&request).await.is_err() {
            return;
        }
        while let Some(chunk) = stream.recv().await {
            bytes.fetch_add(chunk.len() as u64, Ordering::Relaxed);
        }
    }
}

/// Upload over and over. The bytes are counted when the tunnel takes them.
async fn upload(tunnel: Arc<Tunnel>, ip: IpAddr, bytes: Arc<AtomicU64>) {
    const SIZE: usize = 50_000_000;
    let block = [0u8; 16_384];
    while let Ok(mut stream) = tunnel.open_tcp(&ip.to_string(), 80).await {
        let head = format!(
            "POST /__up HTTP/1.1\r\nHost: {LARGE_HOST}\r\nContent-Length: {SIZE}\r\nConnection: close\r\n\r\n"
        );
        let mut sent = stream.send(head.as_bytes()).await;
        let mut left = SIZE;
        while left > 0 && sent.is_ok() {
            let part = left.min(block.len());
            sent = stream.send(&block[..part]).await;
            left -= part;
            bytes.fetch_add(part as u64, Ordering::Relaxed);
        }
        if sent.is_err() {
            return;
        }
        let _ = stream.recv().await;
    }
}

async fn under_load<F>(label: &str, bytes: &AtomicU64, load: F, tunnel: &Tunnel, ip: IpAddr)
where
    F: Future<Output = ()> + Send + 'static,
{
    let load = tokio::spawn(load);
    tokio::time::sleep(Duration::from_secs(2)).await;
    let (before, started) = (bytes.load(Ordering::Relaxed), Instant::now());
    measure(&format!("web during {label}"), || tunnelled(tunnel, ip)).await;
    measure(&format!("dns during {label}"), || dns(tunnel)).await;
    let moved = bytes.load(Ordering::Relaxed) - before;
    println!(
        "{label}: {:.1} Mbit/s, still running={}",
        moved as f64 * 8.0 / 1e6 / started.elapsed().as_secs_f64(),
        !load.is_finished()
    );
    load.abort();
}

async fn dns(tunnel: &Tunnel) -> Result<(), TunnelError> {
    let query = crate::dns_query_packet(0x5150, SMALL_HOST, 1);
    tunnel.resolve(&query).await.map(|_| ())
}

async fn run(url: &str, token: &str) -> Result<(), TunnelError> {
    let find = async |host| {
        let ips = crate::tunnel::resolve_relay_host(host).await;
        ips.into_iter()
            .find(IpAddr::is_ipv4)
            .ok_or(TunnelError::Unresolved)
    };
    let (small, large) = (find(SMALL_HOST).await?, find(LARGE_HOST).await?);
    let started = Instant::now();
    let tunnel = Arc::new(Tunnel::connect(url, token).await?);
    println!(
        "connect: {}ms, early data={}",
        started.elapsed().as_millis(),
        tunnel.early_data()
    );
    // What a lost connection costs once it has been noticed: the address is known.
    for _ in 0..3 {
        let started = Instant::now();
        let again = Tunnel::connect(url, token).await;
        println!(
            "connect again: {}ms ok={}",
            started.elapsed().as_millis(),
            again.is_ok()
        );
    }
    measure("web direct", || direct(small)).await;
    measure("web tunnel", || tunnelled(&tunnel, small)).await;
    measure("dns tunnel", || dns(&tunnel)).await;
    let bytes = Arc::new(AtomicU64::new(0));
    let load = download(Arc::clone(&tunnel), large, Arc::clone(&bytes));
    under_load("download", &bytes, load, &tunnel, small).await;
    tunnel.close();

    // A fresh tunnel, so nothing of the download is left in the way.
    let tunnel = Arc::new(Tunnel::connect(url, token).await?);
    let bytes = Arc::new(AtomicU64::new(0));
    let load = upload(Arc::clone(&tunnel), large, Arc::clone(&bytes));
    under_load("upload", &bytes, load, &tunnel, small).await;
    tunnel.close();
    Ok(())
}

pub fn speed_test() {
    let config = crate::config::load_from(&crate::config::config_path());
    if config.server_url.is_empty() || config.token.is_empty() {
        println!("perde --hiz: config is incomplete");
        return;
    }
    let result = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime.block_on(run(&config.server_url, &config.token)),
        Err(err) => Err(TunnelError::Io(err)),
    };
    if let Err(err) = result {
        println!("perde --hiz: {err}");
    }
}
