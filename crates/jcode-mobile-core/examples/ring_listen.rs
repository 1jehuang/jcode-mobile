//! Print ring steps as they arrive, with the wall clock, using the saved account.
//! Usage: cargo run -p jcode-mobile-core --example ring_listen
use jcode_mobile_core::{AccountStore, cloud, ring_remote::RingRemote};
use std::io::Write;
use std::time::{SystemTime, UNIX_EPOCH};

fn main() {
    let account = AccountStore::default_location().load().or_else(cloud::account_from_jcode_config).expect("no saved account");
    let (_ring, mut updates) = RingRemote::start(account, true);
    while let Some(update) = updates.blocking_recv() {
        let at = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs_f64();
        println!("{at:.4} {update:?}");
        let _ = std::io::stdout().flush();
    }
}
