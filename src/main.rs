fn main() {
    // Rust ignores SIGPIPE by default; restore the conventional CLI behavior
    // so `argus status | head` exits quietly instead of panicking.
    unsafe {
        let _ = nix::sys::signal::signal(
            nix::sys::signal::Signal::SIGPIPE,
            nix::sys::signal::SigHandler::SigDfl,
        );
    }
    if let Err(err) = argus::cli::main() {
        eprintln!("error: {err:#}");
        std::process::exit(1);
    }
}
