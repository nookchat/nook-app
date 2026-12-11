//! Dials a server's socket once and says what happened.
fn main() {
    let server = std::env::args().nth(1).expect("server");
    let address = nook_core::server::socket_address(&nook_core::server::server_url(&server)).expect("address");
    println!("dialing {address}");
    let got = nook_core::rt::block_on(async move { tokio_tungstenite::connect_async(nook_core::server::socket_request(&address)).await });
    match got {
        Ok((_, res)) => println!("open: {}", res.status()),
        Err(e) => println!("failed: {e:?}"),
    }
}
