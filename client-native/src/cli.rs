use anyhow::{Context, Result, bail, ensure};
use std::num::NonZeroUsize;

pub const HELP: &str = "\
Puff native voice
  puff                       Windows desktop
  puff --tray                Windows notification area
  puff --cli                 Interactive console
  puff --version             Show client version
  puff --devices
  puff --check-audio [--input N] [--output N]
  puff USER CODE [--muted] [--no-rnnoise] [--aec] [--input N] [--output N] [--hotkey]
  puff USER CODE [--muted] [--rnnoise] --probe send.s16le receive.s16le

Speech enhancement defaults on for calls, off for file probes. Use --aec for speakers.
Use --devices to find device numbers. Defaults to the system microphone
and speakers. --check-audio plays a short tone and measures mic levels locally.
Calls default to https://dandelions.fun and open the microphone on join.
On Windows, --hotkey registers Ctrl+Alt+M to toggle mute while in game.";

#[derive(Default, Debug, Clone, Copy)]
pub struct Devices {
    pub input: Option<NonZeroUsize>,
    pub output: Option<NonZeroUsize>,
}

#[derive(Debug)]
pub enum Command {
    Help,
    Version,
    List,
    Check(Devices),
    Join {
        user: String,
        code: String,
        devices: Devices,
        muted: bool,
        hotkey: bool,
        denoise: bool,
        aec: bool,
        files: Option<(String, String)>,
    },
}

pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Command> {
    let mut args = args.into_iter();
    let mut positional = Vec::new();
    let mut devices = Devices::default();
    let mut files = None;
    let mut denoise = None;
    let mut aec = false;
    let (mut muted, mut hotkey, mut check, mut list) = (false, false, false, false);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(Command::Help),
            "-V" | "--version" => return Ok(Command::Version),
            "--rnnoise" | "--no-rnnoise" => {
                ensure!(denoise.is_none(), "choose only one RNNoise mode");
                denoise = Some(arg == "--rnnoise");
            }
            "--aec" => aec = true,
            "--muted" => muted = true,
            "--hotkey" => hotkey = true,
            "--devices" => list = true,
            "--check-audio" => check = true,
            "--input" | "--output" => {
                let slot = if arg == "--input" {
                    &mut devices.input
                } else {
                    &mut devices.output
                };
                ensure!(slot.is_none(), "duplicate {arg}");
                *slot = Some(
                    args.next()
                        .context("missing device number")?
                        .parse()
                        .context("use a device number from --devices, starting at 1")?,
                );
            }
            "--probe" => {
                ensure!(files.is_none(), "duplicate --probe");
                files = Some((
                    args.next().context("missing probe source")?,
                    args.next().context("missing probe destination")?,
                ));
            }
            flag if flag.starts_with('-') => bail!("unknown option {flag}, see --help"),
            _ => positional.push(arg),
        }
    }
    let selected = devices.input.is_some() || devices.output.is_some();
    if check || list {
        ensure!(
            check != list
                && positional.is_empty()
                && !aec
                && denoise.is_none()
                && !muted
                && !hotkey
                && files.is_none(),
            "audio diagnostics cannot be combined with a call or another mode"
        );
        ensure!(!list || !selected, "use --devices alone");
        return Ok(if list {
            Command::List
        } else {
            Command::Check(devices)
        });
    }
    ensure!(
        !hotkey || cfg!(windows),
        "--hotkey is only available on Windows"
    );
    ensure!(
        files.is_none() || (!selected && !aec),
        "--probe does not use audio devices"
    );
    if positional.is_empty()
        && !selected
        && !aec
        && denoise.is_none()
        && !muted
        && !hotkey
        && files.is_none()
    {
        return Ok(Command::Help);
    }
    let [user, code]: [String; 2] = positional
        .try_into()
        .map_err(|_| anyhow::anyhow!("expected USER CODE, see --help"))?;
    ensure!(!user.trim().is_empty(), "missing username");
    ensure!(
        code.len() == 4 && code.bytes().all(|b| b.is_ascii_alphanumeric()),
        "invalid invite code"
    );
    Ok(Command::Join {
        user,
        code: code.to_ascii_uppercase(),
        devices,
        muted,
        hotkey,
        aec,
        denoise: denoise.unwrap_or(files.is_none()),
        files,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cmd(line: &str) -> Result<Command> {
        parse(line.split_whitespace().map(str::to_owned))
    }

    #[test]
    fn device_selection_and_mute() {
        let Command::Join {
            code,
            muted,
            devices,
            ..
        } = cmd("alice ab23 --input 2 --muted --output 1").unwrap()
        else {
            panic!()
        };
        assert_eq!(code, "AB23");
        assert!(muted);
        assert_eq!(devices.input.unwrap().get(), 2);
        assert_eq!(devices.output.unwrap().get(), 1);
        assert!(matches!(
            cmd("--check-audio --output 3"),
            Ok(Command::Check(_))
        ));
        assert!(matches!(cmd("--devices"), Ok(Command::List)));
        assert_eq!(cmd("a ab23 --hotkey").is_ok(), cfg!(windows));
    }

    #[test]
    fn denoise_defaults_on_for_live_audio_only() {
        assert!(matches!(
            cmd("a ab23"),
            Ok(Command::Join { denoise: true, .. })
        ));
        assert!(cmd("a ab23 --rnnoise --no-rnnoise").is_err());
        assert!(matches!(
            cmd("a ab23 --probe in out"),
            Ok(Command::Join { denoise: false, .. })
        ));
        assert!(matches!(
            cmd("a ab23 --no-rnnoise"),
            Ok(Command::Join { denoise: false, .. })
        ));
        assert!(matches!(
            cmd("a ab23 --probe in out --rnnoise"),
            Ok(Command::Join { denoise: true, .. })
        ));
        assert!(cmd("--check-audio --rnnoise").is_err());
    }
    #[test]
    fn reject_ambiguous_modes() {
        assert!(matches!(
            cmd("a ab23 --aec"),
            Ok(Command::Join { aec: true, .. })
        ));
        assert!(cmd("a ab23 --probe in out --aec").is_err());
        for line in [
            "alice ab23 --input 0",
            "alice ab23 --output 2 --output 3",
            "--devices --check-audio",
            "alice ab23 --check-audio",
            "alice ab23 --mute",
            "alice ab23 --probe in out --input 1",
            "alice ab23 --probe in",
            "alice ab!3",
        ] {
            assert!(cmd(line).is_err(), "{line}");
        }
    }
}
