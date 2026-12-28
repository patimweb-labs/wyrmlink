//! Runs with more rights than the app, for as long as one round lasts. Makes
//! the network adapter with its few routes and passes packets on, nothing else.
//! What it may do comes over the pipe and is checked.
#![cfg_attr(windows, windows_subsystem = "windows")]
#[tokio::main(flavor = "current_thread")]
async fn main() {
    let argument = std::env::args().nth(1);
    let done = wyrmlink_platform::remote::helper(argument.as_deref()).await;
    // Reading from the pipe may still be waiting in a thread of its own.
    std::process::exit(done.is_err().into())
}
