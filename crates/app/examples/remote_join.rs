//! Stand-in for the phone app when testing `termdenctl remote serve`:
//! `cargo run -p termden --example remote_join -- <pairing text> <line>...`
//! pairs a fresh identity with the token, runs each line, then reconnects
//! without the token (pinned key) and runs `ping`. A second, unpaired identity
//! must be refused. Prints each reply.

use std::time::Duration;

use tether_link::relay::{self, Role};
use tether_link::{Endpoint, Identity, LinkError, SessionInvite};

const PHONE: Endpoint = Endpoint {
    app: "termden",
    name: "test-phone",
    max_frame: 16 << 20,
};

fn connect(
    invite: &SessionInvite,
    identity: &Identity,
    token: &str,
) -> Result<tether_link::Link, LinkError> {
    let stream = relay::dial(&invite.host_addr, Role::Join, &invite.code)?;
    tether_link::join(stream, &invite.bundle, identity, PHONE, token.as_bytes())
}

fn call(link: &tether_link::Link, line: &str) -> String {
    link.send(line.as_bytes()).expect("send");
    String::from_utf8_lossy(&link.recv().expect("reply")).into_owned()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (invite, token) = args[0]
        .rsplit_once('.')
        .expect("pairing text is <invite>.<token>");
    let invite = SessionInvite::decode(invite).expect("invite");
    let phone = Identity::generate();

    let link = connect(&invite, &phone, token).expect("pair");
    println!(
        "paired with {} (safety {})",
        link.remote_name(),
        link.safety_number()
    );
    for line in &args[1..] {
        println!("> {line}\n{}", call(&link, line));
    }
    link.shutdown();

    std::thread::sleep(Duration::from_millis(500));
    let again = connect(&invite, &phone, "").expect("reconnect with pinned key");
    println!("reconnected: ping -> {}", call(&again, "ping"));
    again.shutdown();

    std::thread::sleep(Duration::from_millis(500));
    match connect(&invite, &Identity::generate(), token) {
        Err(LinkError::Refused) => println!("stranger with a used token: refused"),
        other => panic!(
            "stranger was not refused: {:?}",
            other.map(|l| l.remote_name().to_string())
        ),
    }
}
