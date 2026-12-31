#[cfg(all(target_os = "linux", feature = "radio"))]
fn main() -> Result<(), String> {
    use cuesprocket_agent::ble_linux::{dedicated_usb, LinuxRadio};
    let arg = std::env::args()
        .nth(1)
        .ok_or("pass the dedicated speaker adapter index")?;
    let speaker = arg.parse::<u16>().map_err(|_| "invalid speaker index")?;
    let index = dedicated_usb(speaker).map_err(|e| format!("{e:?}"))?;
    LinuxRadio::new(index, Some(speaker))
        .and_then(|mut radio| radio.emergency_stop())
        .map_err(|e| format!("USB stop unconfirmed: {e:?}"))
}
#[cfg(not(all(target_os = "linux", feature = "radio")))]
fn main() {
    eprintln!("Requires Linux and --features radio");
    std::process::exit(2);
}
