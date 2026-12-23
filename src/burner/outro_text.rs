use crate::commands::args::OutroTextArgs;
use anyhow::Result;
use indicatif::{ProgressBar, ProgressStyle};
use std::borrow::Cow;
use std::time::Duration;
use tempfile::tempdir;

use super::consts::{
    BASE_SCALE_FILTER, FONT_SIZE, LINE_SPACING, LINE_STAGGER, OUTRO_LINE_1, OUTRO_LINE_2,
    PADDING_BOTTOM, SLIDE_DUR, SWITCH_TIME,
};
use super::utils::{generate_line_filter, get_video_duration_sec, run_ffmpeg_filter};
use crate::api::client::ApiClient;
use crate::config::Config;
use crate::download::{UserInfo, download_file_into_temp_dir};

pub async fn process_outro_text(
    args: &OutroTextArgs,
    config: &Config,
    api_client: &ApiClient,
) -> Result<()> {
    let pb = ProgressBar::new_spinner();
    pb.set_style(
        ProgressStyle::with_template("{spinner:.green} {msg} [{elapsed_precise}]")?
            .tick_chars("⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏"),
    );
    pb.set_message("burning...");
    pb.enable_steady_tick(Duration::from_millis(80));

    let temp_dir = tempdir()?;
    let res = api_client.get_single_clip(&args.clip_id).await?;

    let user_info = res.clip.overridden_profile_data.as_ref().map_or_else(
        || UserInfo {
            user_id: Cow::Owned(res.clip.creator.id.clone()),
            display_name: Cow::Owned(res.clip.creator.name.clone()),
            username: Cow::Owned(format!("@{}", res.clip.creator.username)),
        },
        |profile| UserInfo {
            user_id: Cow::Owned(format!("profile_{}", profile.id)),
            display_name: Cow::Owned(profile.line1.clone()),
            username: Cow::Owned(profile.line2.clone()),
        },
    );

    pb.set_message(format!("burning {}...", res.clip.title));

    let video_path =
        download_file_into_temp_dir(&res.clip.url, &temp_dir, &api_client.client).await?;

    let font_path_str = config.fs.font_file.to_string_lossy().replace('\\', "\\\\");
    let y_bottom = format!("h-({FONT_SIZE}+{PADDING_BOTTOM})");
    let y_top = format!("h-({FONT_SIZE}*2+{PADDING_BOTTOM}+{LINE_SPACING}+({FONT_SIZE}/8))");

    let duration_sec = get_video_duration_sec(&video_path)?;

    let end_anchor_sec = (duration_sec - args.padding).max(0.0);
    let switch_sec = (end_anchor_sec - SWITCH_TIME.as_secs_f64()).max(0.0);

    let slide_sec = SLIDE_DUR.as_secs_f64();
    let stagger_sec = LINE_STAGGER.as_secs_f64();

    let text_1_line_1_in = -slide_sec;
    let text_1_line_2_in = -slide_sec;
    let text_1_line_1_out = switch_sec - slide_sec - stagger_sec;
    let text_1_line_2_out = switch_sec - slide_sec;

    let text_2_line_1_in = switch_sec;
    let text_2_line_2_in = switch_sec + stagger_sec;

    let text_2_line_1_out =
        (end_anchor_sec - slide_sec - stagger_sec).max(text_2_line_1_in + slide_sec);
    let text_2_line_2_out = (end_anchor_sec - slide_sec).max(text_2_line_2_in + slide_sec);

    let filter_text_1_line_1 = generate_line_filter(
        &user_info.display_name,
        &font_path_str,
        &y_top,
        text_1_line_1_in,
        text_1_line_1_out,
        &format!("between(t,0,{switch_sec})"),
    );

    let filter_text_1_line_2 = generate_line_filter(
        &user_info.username,
        &font_path_str,
        &y_bottom,
        text_1_line_2_in,
        text_1_line_2_out,
        &format!("between(t,0,{switch_sec})"),
    );

    let filter_text_2_line_1 = generate_line_filter(
        OUTRO_LINE_1,
        &font_path_str,
        &y_top,
        text_2_line_1_in,
        text_2_line_1_out,
        &format!("gt(t,{text_2_line_1_in})"),
    );

    let filter_text_2_line_2 = generate_line_filter(
        OUTRO_LINE_2,
        &font_path_str,
        &y_bottom,
        text_2_line_2_in,
        text_2_line_2_out,
        &format!("gt(t,{text_2_line_2_in})"),
    );

    let drawtext_and_scale_filter = format!(
        "{BASE_SCALE_FILTER},{filter_text_1_line_1},{filter_text_1_line_2},{filter_text_2_line_1},{filter_text_2_line_2}"
    );

    run_ffmpeg_filter(&video_path, &args.output, &drawtext_and_scale_filter, pb)?;

    Ok(())
}
