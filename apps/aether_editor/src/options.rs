//! Command-line options.

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Options {
    pub scene: Option<std::path::PathBuf>,
    pub mcp_stdio: bool,
    pub mcp_http: Option<u16>,
    pub blender_link: bool,
}

#[cfg(not(target_arch = "wasm32"))]
pub const HELP: &str = "\
Usage: aether_editor [OPTIONS] [SCENE]

  SCENE               Scene file to open (.aether)
  --mcp-stdio         Serve MCP on standard input and output
  --mcp-http[=PORT]   Serve MCP at http://127.0.0.1:PORT/mcp (default port 7878)
  --blender-link      Let the Aether add-on in Blender connect
  --help              Show this help";

#[cfg(not(target_arch = "wasm32"))]
impl Options {
    /// Returns `None` if help was requested.
    pub fn parse(arguments: impl Iterator<Item = String>) -> Result<Option<Self>, String> {
        let mut options = Self::default();
        for argument in arguments {
            match argument.as_str() {
                "--help" | "-h" => return Ok(None),
                "--mcp-stdio" => options.mcp_stdio = true,
                "--blender-link" => options.blender_link = true,
                "--mcp-http" => {
                    options.mcp_http = Some(aether_agent::HttpServer::DEFAULT_PORT);
                }
                other => {
                    if let Some(port) = other.strip_prefix("--mcp-http=") {
                        options.mcp_http =
                            Some(port.parse().map_err(|_| format!("Invalid port: {port}"))?);
                    } else if other.starts_with('-') {
                        return Err(format!("Unknown option: {other}"));
                    } else if options.scene.replace(other.into()).is_some() {
                        return Err("Only one scene can be opened".to_owned());
                    }
                }
            }
        }
        Ok(Some(options))
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    #[test]
    fn parses_options() {
        let parse = |args: &[&str]| Options::parse(args.iter().map(|s| s.to_string()));
        let expected = Options {
            scene: Some("a b.aether".into()),
            mcp_stdio: true,
            mcp_http: Some(9000),
            blender_link: true,
        };
        let all = ["--mcp-stdio", "a b.aether", "--mcp-http=9000", "--blender-link"];
        assert_eq!(parse(&all), Ok(Some(expected)));
        assert!(!parse(&[]).unwrap().unwrap().blender_link, "it is off unless asked for");
        assert_eq!(parse(&["--mcp-http"]).unwrap().unwrap().mcp_http, Some(7878));
        assert_eq!(parse(&["--help"]), Ok(None));
        for bad in [&["--nope"][..], &["--mcp-http=x"], &["a", "b"]] {
            assert!(parse(bad).is_err());
        }
    }
}
