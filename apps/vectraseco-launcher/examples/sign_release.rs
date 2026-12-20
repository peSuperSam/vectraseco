//! Release signing, run by the owner only.
//!
//! `keygen <keyfile>` writes a new private key and prints the public one.
//! `sign <keyfile> <manifest>` writes `<manifest>.sig`.

use std::io::Write;

use ed25519_dalek::{Signer, SigningKey};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["keygen", keyfile] => {
            let mut seed = [0; 32];
            getrandom::fill(&mut seed).map_err(|error| error.to_string())?;
            std::fs::File::options()
                .write(true)
                .create_new(true)
                .open(keyfile)?
                .write_all(hex(&seed).as_bytes())?;
            let public = SigningKey::from_bytes(&seed).verifying_key();
            println!("UPDATE_PUBLIC_KEY = {}", hex(public.as_bytes()));
        }
        ["sign", keyfile, manifest] => {
            let text = std::fs::read_to_string(keyfile)?;
            let text = text.trim();
            let mut seed = [0; 32];
            if text.len() != 64 || !text.is_ascii() {
                return Err("the key file is not 64 hex digits".into());
            }
            for (index, byte) in seed.iter_mut().enumerate() {
                *byte = u8::from_str_radix(&text[index * 2..index * 2 + 2], 16)?;
            }
            let signature = SigningKey::from_bytes(&seed).sign(&std::fs::read(manifest)?);
            std::fs::write(format!("{manifest}.sig"), hex(&signature.to_bytes()))?;
        }
        _ => return Err("usage: keygen <keyfile> | sign <keyfile> <manifest>".into()),
    }
    Ok(())
}
