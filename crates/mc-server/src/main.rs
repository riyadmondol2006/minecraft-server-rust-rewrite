//! `mcrs` — drop-in replacement for `java -jar server.jar nogui`.

fn main() {
    let mut opts = match mc_server::Options::from_args(std::env::args().skip(1)) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("mcrs: {e}");
            std::process::exit(2);
        }
    };
    opts.log_setup = Some(std::sync::Arc::new(mc_server::init_logging(&opts.dir)));
    // The game runs on a thread named like vanilla's ("Server thread"), which also names it in
    // every log line; the main thread only waits for it.
    let server = std::thread::Builder::new()
        .name(mc_server::logging::crash::SERVER_THREAD.into())
        .stack_size(16 << 20)
        .spawn(move || mc_server::run(opts));
    let code = match server.map(|h| h.join()) {
        Ok(Ok(Ok(()))) => 0,
        Ok(Ok(Err(e))) => {
            tracing::error!("Failed to start the minecraft server: {e:#}");
            1
        }
        // a panic: the hook already wrote the crash report
        Ok(Err(_)) => 1,
        Err(e) => {
            eprintln!("mcrs: cannot start the server thread: {e}");
            1
        }
    };
    mc_server::logging::flush();
    mc_server::logging::rotate::wait_idle();
    std::process::exit(code);
}
