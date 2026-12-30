//! Read test vectors as (scaled payload, sequence, delay, cancel) tuples.
use cuesprocket_agent::wire::{encode, Command};
use std::io::{self, BufRead};
fn main() {
    for line in io::stdin().lock().lines() {
        let (payload, sequence, delay_ms, cancel): (Vec<u8>, u16, u8, bool) =
            serde_json::from_str(&line.unwrap()).unwrap();
        let op = if cancel {
            Command::Blackout
        } else {
            Command::Show { delay_ms }
        };
        let frame = encode(&payload, sequence, op).unwrap();
        println!("{}", serde_json::to_string(&frame).unwrap());
    }
}
