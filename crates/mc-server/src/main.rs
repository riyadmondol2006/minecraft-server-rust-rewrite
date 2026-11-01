//! `mcrs` — drop-in replacement for `java -jar server.jar nogui`.

fn main() {
    let opts = match mc_server::Options::from_args(std::env::args().skip(1)) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("mcrs: {e}");
            std::process::exit(2);
        }
    };
    mc_server::init_logging(&opts.dir);
    if let Err(e) = mc_server::run(opts) {
        tracing::error!("Failed to start the minecraft server: {e:#}");
        std::process::exit(1);
    }
}
