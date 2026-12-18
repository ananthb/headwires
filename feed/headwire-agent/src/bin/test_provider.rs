//! Interop fixture: a real ubus object served over a real `ubusd`, standing in
//! for `headwire-safety`'s ubus surface. The HEAD client calling this through
//! the Noise tunnel and the agent's relay is the §6.2 proof.
//!
//! Test harness only; never installed on devices.
//!
//! usage: hwtest-provider <ubus socket path>

use std::env;
use std::io::{self, Write};
use std::path::Path;
use std::process;

use headwire_proto::ubus::{
    ArgSpec, BlobMsgType, MethodSpec, UbusConn, STATUS_METHOD_NOT_FOUND, STATUS_OK,
};
use serde_json::{Map, Value};

const ECHO_ARGS: &[ArgSpec] = &[ArgSpec {
    name: "msg",
    typ: BlobMsgType::String,
}];

const HWTEST_METHODS: &[MethodSpec] = &[MethodSpec {
    name: "echo",
    args: ECHO_ARGS,
}];

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.len() != 2 {
        eprintln!("usage: hwtest-provider <ubus socket>");
        process::exit(2);
    }

    let mut conn = match UbusConn::connect(Path::new(&args[1])) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("hwtest-provider: cannot connect to {}: {e:#}", args[1]);
            process::exit(1);
        }
    };

    if let Err(e) = conn.add_object("hwtest", HWTEST_METHODS) {
        eprintln!("hwtest-provider: object registration failed: {e:#}");
        process::exit(1);
    }

    println!("hwtest-provider ready");
    let _ = io::stdout().flush();

    loop {
        match conn.recv_invoke() {
            Ok(Some(req)) => {
                if req.method == "echo" {
                    let mut out = Map::new();
                    if let Some(msg) = req.args.get("msg") {
                        out.insert("msg".to_string(), msg.clone());
                    }
                    out.insert("from".to_string(), Value::String("c-provider".to_string()));
                    if let Err(e) = conn.reply_data(&req, &out) {
                        eprintln!("hwtest-provider: reply_data failed: {e:#}");
                    }
                    if let Err(e) = conn.reply_status(&req, STATUS_OK) {
                        eprintln!("hwtest-provider: reply_status failed: {e:#}");
                    }
                } else {
                    let _ = conn.reply_status(&req, STATUS_METHOD_NOT_FOUND);
                }
            }
            Ok(None) => break,
            Err(e) => {
                eprintln!("hwtest-provider: recv_invoke error: {e:#}");
                process::exit(1);
            }
        }
    }
}
