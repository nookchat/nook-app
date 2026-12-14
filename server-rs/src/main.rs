//! The Nook server, in Rust. It does what `server/` (the Node one) does, over the same API, with
//! the same settings, the same database and the same files, so one can take the other's place.

mod addresses;
mod api;
mod cluster;
mod config;
mod db;
mod files;
mod gifs;
mod http;
mod import;
#[allow(dead_code)]
mod js;
mod links;
mod live;
mod preview;
mod push;
mod sockets;
mod store;
mod util;
mod webhooks;

use std::convert::Infallible;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::{TokioIo, TokioTimer};
use socket2::{Domain, Socket, Type};
use tokio::net::{TcpListener, TcpStream};

use config::{CONFIG, VERSION};
use http::Fail;

#[cfg(target_env = "musl")]
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

/// Cluster long polls wait up to 25 s; a quiet connection is kept past that.
const QUIET: Duration = Duration::from_secs(66);

fn listen(address: SocketAddr) -> std::io::Result<TcpListener> {
    let socket = Socket::new(Domain::for_address(address), Type::STREAM, None)?;
    if address.is_ipv6() {
        socket.set_only_v6(false)?;
    }
    // On Windows this would let two servers share the port, each getting some of the connections.
    #[cfg(unix)]
    socket.set_reuse_address(true)?;
    socket.set_nonblocking(true)?;
    socket.bind(&address.into())?;
    socket.listen(1024)?;
    TcpListener::from_std(socket.into())
}

/// Listens on every address, over IPv6 and IPv4, or over IPv4 where there is no IPv6.
fn listen_everywhere(port: u16) -> std::io::Result<TcpListener> {
    match listen((Ipv6Addr::UNSPECIFIED, port).into()) {
        Err(err) if err.kind() != std::io::ErrorKind::AddrInUse => listen((Ipv4Addr::UNSPECIFIED, port).into()),
        listening => listening,
    }
}

/// Requests that have not been answered yet.
static ANSWERING: AtomicUsize = AtomicUsize::new(0);
/// How long they get to end when the server stops.
const LAST_ANSWERS: Duration = Duration::from_secs(3);

struct Answering;

impl Answering {
    fn new() -> Self {
        ANSWERING.fetch_add(1, Ordering::SeqCst);
        Answering
    }
}

impl Drop for Answering {
    fn drop(&mut self) {
        ANSWERING.fetch_sub(1, Ordering::SeqCst);
    }
}

async fn answers_end() {
    while ANSWERING.load(Ordering::SeqCst) > 0 {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // The last answer is written out after it is made.
    tokio::time::sleep(Duration::from_millis(50)).await;
}

async fn serve(stream: TcpStream, peer: SocketAddr) {
    let _ = stream.set_nodelay(true);
    let answer = service_fn(move |req| async move {
        let _answering = Answering::new();
        Ok::<_, Infallible>(api::handle(req, peer.ip()).await)
    });
    // What goes wrong here is the other end going away.
    let _ = http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(QUIET)
        // A caller that sends its request and hangs up, as many webhooks do, still has it done.
        .half_close(true)
        .serve_connection(TokioIo::new(stream), answer)
        .with_upgrades()
        .await;
}

/// Every socket is an open file. Many systems allow 1024 until a program asks for more.
#[cfg(unix)]
fn allow_many_sockets() {
    // SAFETY: both calls only read and write the struct they are given.
    unsafe {
        let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
        if libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) == 0 && limit.rlim_cur < limit.rlim_max {
            limit.rlim_cur = limit.rlim_max;
            libc::setrlimit(libc::RLIMIT_NOFILE, &limit);
        }
    }
}

#[cfg(not(unix))]
fn allow_many_sockets() {}

#[cfg(unix)]
async fn told_to_stop() {
    use tokio::signal::unix::{signal, SignalKind};
    let mut term = signal(SignalKind::terminate()).expect("SIGTERM can be heard");
    let mut int = signal(SignalKind::interrupt()).expect("SIGINT can be heard");
    tokio::select! {
        _ = term.recv() => {}
        _ = int.recv() => {}
    }
}

#[cfg(not(unix))]
async fn told_to_stop() {
    let _ = tokio::signal::ctrl_c().await;
}

fn say_hello() {
    let turn = match CONFIG.has_turn() {
        true => format!("TURN at {}{}", CONFIG.turn_urls.join(" "), if CONFIG.turn_only { " for every call" } else { "" }),
        false => "no TURN".into(),
    };
    let pages = if CONFIG.any_origin { "any page".into() } else { format!("pages from {}", CONFIG.origins.join(" ")) };
    let cluster = if CONFIG.clustered { format!("cluster of {}", CONFIG.peers.len() + 1) } else { "no cluster".into() };
    println!("[nook] {VERSION} (Rust) on :{}, keeping spaces in Postgres, {turn}, {pages}, {cluster}", CONFIG.port);
}

async fn start() -> Result<(), Fail> {
    allow_many_sockets();
    db::ready().await?;
    db::migrate().await?;
    import::import_files().await?;
    files::clear_incoming().await;
    let listener = listen_everywhere(CONFIG.port)?;
    say_hello();
    cluster::start();
    tokio::spawn(sockets::keep_time());
    tokio::spawn(async {
        loop {
            tokio::time::sleep(Duration::from_secs(60)).await;
            http::sweep();
            links::sweep();
            webhooks::sweep();
        }
    });

    let stopped = told_to_stop();
    tokio::pin!(stopped);
    let mut open = tokio::task::JoinSet::new();
    loop {
        tokio::select! {
            _ = &mut stopped => break,
            Some(_) = open.join_next(), if !open.is_empty() => {}
            accepted = listener.accept() => match accepted {
                Ok((stream, peer)) => {
                    open.spawn(serve(stream, peer));
                }
                Err(err) => {
                    // Too many open files, most often: some will close.
                    eprintln!("[nook] a connection was not taken: {err}");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            },
        }
    }
    drop(listener);
    sockets::close_all();
    // What is being answered and written gets a moment to end. Quiet connections would wait for ever.
    let _ = tokio::time::timeout(LAST_ANSWERS, answers_end()).await;
    let _ = tokio::time::timeout(Duration::from_secs(1), store::finish()).await;
    db::close();
    Ok(())
}

#[tokio::main]
async fn main() {
    let code = match start().await {
        Ok(()) => 0,
        Err(err) => {
            eprintln!("[nook] {}", err.text());
            1
        }
    };
    std::process::exit(code);
}
