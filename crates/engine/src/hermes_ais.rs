//! The Hermes AIs that Craft runs on this computer, as setup needs them (#2840). The `ai` crate
//! owns the `[ai]` settings and reads them here; the `setup` crate can't depend on it, so the apps
//! give it the reader.

/// A Hermes AI that runs on this computer and is enabled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HermesAi {
    pub name: String,
    /// Craft runs the AI as Hermes over ACP, and gives it our server in each session.
    pub acp: bool,
    /// The arguments of the Hermes command. A `-p` or `--profile` argument picks the profile.
    pub args: Vec<String>,
}

/// Reads the Hermes AIs from the `[ai]` settings table with the rules that run them.
pub trait HermesAiReader {
    /// The enabled Hermes AIs on this computer; none when the table can't be read.
    fn local_hermes_ais(ai: &toml::Table) -> Vec<HermesAi>;
}
