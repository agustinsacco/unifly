use clap::Args;

#[derive(Debug, Args)]
pub struct SchemaArgs {
    /// Command or group to describe, such as `devices list` or `firewall`; all when left out
    #[arg(value_name = "COMMAND")]
    pub command: Vec<String>,
}
