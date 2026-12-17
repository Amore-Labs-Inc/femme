//! The runner's command line.

use femme_app_host::wayland::Layer;
use std::path::PathBuf;
use std::time::Duration;

pub const USAGE: &str = "\
femme-app-run: open a FEMME app in an ordinary window, with no FEMME.

usage: femme-app-run <library> [options]

  <library>        the app, built as a shared library (libtown.so)
  --feed <file>    the feed to hand it (default: the bundled sample). The file is read
                   again whenever it changes, and the app gets the new feed.
  --size <WxH>     the window's size in logical pixels (default 1280x720)
  --scale <f>      tell the app the display scale is f (1.25, 2, ...) whatever the monitor's
                   is: to see an app's text and layout at a scale this screen does not have
  --seconds <n>    close after n seconds (default: run until the window is closed)
  --cycles <n>     start and stop the app n times in this one process, --seconds each
                   (default 2), printing the memory in use after each stop
  --script         send the app a fixed set of input events through the interface
                   (move, wheel, a key, clicks across the window) and ask for a resize:
                   a check that needs no hands
  --inside <below|above>
                   show the app in a rectangle of the runner's window, the way FEMME does
                   (Wayland only): the runner draws the rest of the window itself. `below`
                   puts the app under the window, seen through a hole; `above` over it
";

#[derive(Debug, Clone, PartialEq)]
pub struct Args {
    pub library: PathBuf,
    pub feed: Option<PathBuf>,
    pub size: (u32, u32),
    pub scale: Option<f32>,
    pub seconds: Option<Duration>,
    pub cycles: u32,
    pub script: bool,
    pub inside: Option<Layer>,
}

impl Args {
    /// Reads the arguments after the program's name. `Err` holds what to tell the user.
    pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Self, String> {
        let mut args = args.into_iter();
        let mut library = None;
        let mut feed = None;
        let mut size = (1280, 720);
        let mut scale = None;
        let mut seconds = None;
        let mut cycles = 1;
        let mut script = false;
        let mut inside = None;

        while let Some(arg) = args.next() {
            let mut value = |name: &str| args.next().ok_or(format!("{name} needs a value"));
            match arg.as_str() {
                "-h" | "--help" => return Err(USAGE.into()),
                "--feed" => feed = Some(PathBuf::from(value("--feed")?)),
                "--size" => size = parse_size(&value("--size")?)?,
                "--scale" => {
                    let wanted = value("--scale")?.parse::<f32>().ok();
                    scale = Some(
                        wanted
                            .filter(|s| s.is_finite() && *s >= 0.5 && *s <= 8.0)
                            .ok_or("--scale wants a number from 0.5 to 8, like 1.25")?,
                    );
                }
                "--seconds" => seconds = Some(parse_seconds(&value("--seconds")?)?),
                "--cycles" => {
                    cycles = value("--cycles")?
                        .parse()
                        .ok()
                        .filter(|n| *n >= 1)
                        .ok_or("--cycles needs a whole number, 1 or more")?;
                }
                "--script" => script = true,
                "--inside" => {
                    inside = Some(match value("--inside")?.as_str() {
                        "below" => Layer::Below,
                        "above" => Layer::Above,
                        other => return Err(format!("--inside wants below or above, not {other}")),
                    });
                }
                option if option.starts_with('-') => {
                    return Err(format!("unknown option {option}\n\n{USAGE}"))
                }
                _ if library.is_none() => library = Some(PathBuf::from(&arg)),
                _ => return Err(format!("one library at a time; what is {arg}?")),
            }
        }
        let library = library.ok_or(USAGE)?;
        // Several cycles with no length would never get past the first.
        if cycles > 1 && seconds.is_none() {
            seconds = Some(Duration::from_secs(2));
        }
        Ok(Self {
            library,
            feed,
            size,
            scale,
            seconds,
            cycles,
            script,
            inside,
        })
    }
}

fn parse_size(text: &str) -> Result<(u32, u32), String> {
    let bad = || format!("--size wants WIDTHxHEIGHT, like 1280x720, not {text}");
    let (w, h) = text.split_once(['x', 'X']).ok_or_else(bad)?;
    match (w.parse(), h.parse()) {
        (Ok(w), Ok(h)) if w > 0 && h > 0 => Ok((w, h)),
        _ => Err(bad()),
    }
}

fn parse_seconds(text: &str) -> Result<Duration, String> {
    text.parse::<f64>()
        .ok()
        .filter(|s| s.is_finite() && *s > 0.0)
        .map(Duration::from_secs_f64)
        .ok_or(format!("--seconds wants a number above 0, not {text}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> Result<Args, String> {
        Args::parse(line.split_whitespace().map(String::from))
    }

    #[test]
    fn a_library_alone_is_enough() {
        let args = parse("target/debug/libtown.so").unwrap();
        assert_eq!(args.library, PathBuf::from("target/debug/libtown.so"));
        assert_eq!(
            (args.size, args.cycles, args.script),
            ((1280, 720), 1, false)
        );
        assert!(args.feed.is_none() && args.seconds.is_none() && args.scale.is_none());
    }

    #[test]
    fn every_option() {
        let args =
            parse("--feed f.json a.so --size 800x600 --seconds 1.5 --cycles 50 --script").unwrap();
        assert_eq!(args.feed, Some(PathBuf::from("f.json")));
        assert_eq!(args.size, (800, 600));
        assert_eq!(args.seconds, Some(Duration::from_millis(1500)));
        assert_eq!((args.cycles, args.script), (50, true));
    }

    #[test]
    fn cycles_get_a_length() {
        assert_eq!(
            parse("a.so --cycles 3").unwrap().seconds,
            Some(Duration::from_secs(2))
        );
        assert_eq!(parse("a.so --cycles 1").unwrap().seconds, None);
    }

    #[test]
    fn what_is_wrong_is_said() {
        assert!(parse("").unwrap_err().contains("usage:"));
        assert!(parse("--help").unwrap_err().contains("usage:"));
        assert!(parse("a.so b.so").unwrap_err().contains("b.so"));
        assert!(parse("a.so --size big").unwrap_err().contains("1280x720"));
        assert!(parse("a.so --size 0x10").is_err());
        assert!(parse("a.so --seconds -1").is_err());
        assert!(parse("a.so --scale 0").unwrap_err().contains("1.25"));
        assert!(parse("a.so --scale huge").is_err());
        assert!(parse("a.so --cycles 0").is_err());
        assert!(parse("a.so --feed").unwrap_err().contains("needs a value"));
        assert!(parse("a.so --fast").unwrap_err().contains("--fast"));
    }
}
