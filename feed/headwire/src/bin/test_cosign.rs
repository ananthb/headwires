//! Test helper for `test/safety/run.sh`: generates a fresh P-384 keypair and
//! signs a synthetic firmware fixture into a Sigstore Bundle v0.3 JSON file.
//!
//! usage: hwtest-cosign <image_path> <pub_pem_out> <bundle_out>

use std::env;
use std::fs;
use std::process::ExitCode;

use headwire_proto::cosign::{generate_test_cosign_keypair, sign_cosign_bundle};

fn main() -> ExitCode {
    let args: Vec<String> = env::args().collect();
    if args.len() != 4 {
        eprintln!("usage: hwtest-cosign <image_path> <pub_pem_out> <bundle_out>");
        return ExitCode::from(2);
    }

    let img = match fs::read(&args[1]) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("hwtest-cosign: read {}: {e}", args[1]);
            return ExitCode::FAILURE;
        }
    };

    let (signing_key, pub_pem) = generate_test_cosign_keypair();
    let bundle = match sign_cosign_bundle(&signing_key, &img) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("hwtest-cosign: sign failed: {e:#}");
            return ExitCode::FAILURE;
        }
    };

    if let Err(e) = fs::write(&args[2], pub_pem.as_bytes()) {
        eprintln!("hwtest-cosign: write {}: {e}", args[2]);
        return ExitCode::FAILURE;
    }
    if let Err(e) = fs::write(&args[3], bundle.as_bytes()) {
        eprintln!("hwtest-cosign: write {}: {e}", args[3]);
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}
