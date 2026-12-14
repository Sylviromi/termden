//! Stand-in for the phone app when testing `termdenctl remote serve`:
//! `cargo run -p termden --example remote_join -- <pairing code> <line>...`
//! pairs a fresh identity with the code (checking the PC's keys against its
//! fingerprint), runs each line, then reconnects without the token (pinned
//! key) and runs `ping`. A second, unpaired identity must be refused.

use std::io::Read;
use std::time::Duration;

use sha2::{Digest, Sha256};
use tether_link::relay::{self, Role};
use tether_link::{Endpoint, Identity, Link, LinkError, PreKeyBundle};

const PHONE: Endpoint = Endpoint {
    app: "termden",
    name: "test-phone",
    max_frame: 16 << 20,
};

fn unbase32(text: &str) -> Vec<u8> {
    let (mut bits, mut acc, mut out) = (0u32, 0u64, Vec::new());
    for c in text.bytes() {
        let v = if c.is_ascii_uppercase() {
            c - b'A'
        } else {
            c - b'2' + 26
        };
        acc = (acc << 5) | u64::from(v);
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    out
}

fn connect(
    relay_addr: &str,
    code: &str,
    fp: &[u8],
    id: &Identity,
    token: &str,
) -> Result<Link, LinkError> {
    let mut stream = relay::dial(relay_addr, Role::Join, code)?;
    let mut len = [0u8; 4];
    stream.read_exact(&mut len)?;
    let mut bundle = vec![0u8; u32::from_be_bytes(len) as usize];
    stream.read_exact(&mut bundle)?;
    assert_eq!(
        &Sha256::digest(&bundle)[..16],
        fp,
        "PC keys do not match the fingerprint"
    );
    let bundle: PreKeyBundle = serde_json::from_slice(&bundle).expect("bundle");
    tether_link::join(stream, &bundle, id, PHONE, token.as_bytes())
}

fn call(link: &Link, line: &str) -> String {
    link.send(line.as_bytes()).expect("send");
    String::from_utf8_lossy(&link.recv().expect("reply")).into_owned()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let rest = args[0].strip_prefix("TD1:").expect("TD1: pairing code");
    let parts: Vec<&str> = rest.split('/').collect();
    let (relay_addr, code) = (parts[0], parts[1].to_lowercase());
    let secret = unbase32(parts[2]);
    let token: String = secret[..16].iter().map(|b| format!("{b:02x}")).collect();
    let fp = &secret[16..];
    let phone = Identity::generate();

    let link = connect(relay_addr, &code, fp, &phone, &token).expect("pair");
    println!(
        "paired with {} (safety {})",
        link.remote_name(),
        link.safety_number()
    );
    // Tagged lines (`#<id> <line>`) are sent together; replies print as they
    // arrive, so a quick one overtaking a long poll shows they run in parallel.
    let (tagged, plain): (Vec<&String>, Vec<&String>) =
        args[1..].iter().partition(|l| l.starts_with('#'));
    for line in plain {
        println!("> {line}\n{}", call(&link, line));
    }
    for line in &tagged {
        link.send(line.as_bytes()).expect("send");
    }
    for _ in &tagged {
        let reply = String::from_utf8_lossy(&link.recv().expect("reply")).into_owned();
        println!("< {}", reply.chars().take(200).collect::<String>());
    }
    link.shutdown();

    std::thread::sleep(Duration::from_millis(500));
    let again = connect(relay_addr, &code, fp, &phone, "").expect("reconnect with pinned key");
    println!("reconnected: ping -> {}", call(&again, "ping"));
    again.shutdown();

    std::thread::sleep(Duration::from_millis(500));
    match connect(relay_addr, &code, fp, &Identity::generate(), &token) {
        Err(LinkError::Refused) => println!("stranger with a used token: refused"),
        other => panic!(
            "stranger was not refused: {:?}",
            other.map(|l| l.remote_name().to_string())
        ),
    }
}
