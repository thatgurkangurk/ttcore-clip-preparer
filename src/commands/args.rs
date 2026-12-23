use anyhow::{Result, bail, ensure};
use clap::Args;
use std::path::PathBuf;

pub const DEFAULT_LINE_SETS: usize = 2;
pub const MAX_EXTRA_LINE_SETS: usize = 7;
pub const MAX_TOTAL_LINE_SETS: usize = DEFAULT_LINE_SETS + MAX_EXTRA_LINE_SETS;

#[derive(Args, Debug, Clone)]
pub struct IntroTextArgs {
    #[arg(long)]
    pub clip_id: String,

    #[arg(short, long)]
    pub output: PathBuf,

    /// optional extra 2-line sets appended after defaults (max 7 additional)
    #[arg(long = "lines", num_args = 2, value_names = ["LINE1", "LINE2"])]
    pub lines: Vec<String>,

    /// optional delay in seconds before text starts
    #[arg(long, default_value_t = 0.0)]
    pub delay: f64,
}

impl IntroTextArgs {
    pub fn extra_line_sets(&self) -> Result<Vec<(&str, &str)>> {
        if self.lines.is_empty() {
            return Ok(Vec::new());
        }

        ensure!(
            self.lines.len() % 2 == 0,
            "--lines requires pairs of 2 values (LINE1 LINE2)"
        );

        let sets: Vec<(&str, &str)> = self
            .lines
            .chunks_exact(2)
            .map(|pair| (pair[0].as_str(), pair[1].as_str()))
            .collect();

        if sets.len() > MAX_EXTRA_LINE_SETS {
            bail!(
                "max {MAX_EXTRA_LINE_SETS} additional 2-line sets allowed (got {})",
                sets.len()
            );
        }

        Ok(sets)
    }
}

#[derive(Args, Debug, Clone)]
pub struct OutroTextArgs {
    #[arg(short, long)]
    pub clip_id: String,
    #[arg(short, long)]
    pub output: PathBuf,
    /// optional seconds of padding before the video ends to trigger the outro sequence
    #[arg(long, default_value_t = 0.0)]
    pub padding: f64,
}

#[derive(Args, Debug, Clone)]
pub struct BurnSingleClipArgs {
    #[arg(short, long)]
    pub output: PathBuf,
    #[arg(long)]
    pub clip_id: String,
}
