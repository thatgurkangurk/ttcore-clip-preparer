use crate::commands::args::{IntroTextArgs, MAX_TOTAL_LINE_SETS};
use anyhow::{Result, bail};
use futures_util::StreamExt;
use indicatif::{ProgressBar, ProgressStyle};
use std::borrow::Cow;
use std::time::Duration;
use tempfile::tempdir;
use tokio::io::AsyncWriteExt;

use super::consts::{
    BASE_SCALE_FILTER, FONT_SIZE, INTRO_LINE_1, INTRO_LINE_2, LINE_SPACING, LINE_STAGGER,
    PADDING_BOTTOM, SLIDE_DUR, SWITCH_TIME,
};
use super::utils::{generate_line_filter, run_ffmpeg_filter};
use crate::api::client::ApiClient;
use crate::config::Config;
use crate::download::UserInfo;

pub async fn process_intro_text(
    args: &IntroTextArgs,
    config: &Config,
    api_client: &ApiClient,
) -> Result<()> {
    let extra_sets = args.extra_line_sets()?;
    let delay_sec = args.delay.max(0.0);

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

    let font_path_str = config.fs.font_file.to_string_lossy().replace('\\', "\\\\");
    let y_bottom = format!("h-({FONT_SIZE}+{PADDING_BOTTOM})");
    let y_top = format!("h-({FONT_SIZE}*2+{PADDING_BOTTOM}+{LINE_SPACING}+({FONT_SIZE}/8))");

    let mut line_sets: Vec<(Cow<'_, str>, Cow<'_, str>)> = Vec::with_capacity(MAX_TOTAL_LINE_SETS);
    for (line_1, line_2) in extra_sets {
        line_sets.push((Cow::Borrowed(line_1), Cow::Borrowed(line_2)));
    }
    line_sets.push((Cow::Borrowed(INTRO_LINE_1), Cow::Borrowed(INTRO_LINE_2)));
    line_sets.push((
        Cow::Borrowed(user_info.display_name.as_ref()),
        Cow::Borrowed(user_info.username.as_ref()),
    ));

    if line_sets.len() > MAX_TOTAL_LINE_SETS {
        bail!(
            "max {MAX_TOTAL_LINE_SETS} sets of 2 lines allowed (got {})",
            line_sets.len()
        );
    }

    let switch_sec = SWITCH_TIME.as_secs_f64();
    let slide_sec = SLIDE_DUR.as_secs_f64();
    let stagger_sec = LINE_STAGGER.as_secs_f64();
    let duration_max = 99999.0;

    let total_sets = line_sets.len();
    let mut filters = Vec::with_capacity(total_sets * 2);

    for (i, (line_1, line_2)) in line_sets.iter().enumerate() {
        let start = delay_sec + switch_sec * (i as f64);
        let end = delay_sec + switch_sec * ((i + 1) as f64);
        let is_last = i + 1 == total_sets;

        let line_1_in = start;
        let line_2_in = start + stagger_sec;

        let (line_1_out, line_2_out, enable_expr) = if is_last {
            (
                duration_max,
                duration_max,
                if i == 0 && delay_sec == 0.0 {
                    "gte(t,0)".to_string()
                } else {
                    format!("gt(t,{start})")
                },
            )
        } else {
            let out_1 = (end - slide_sec - stagger_sec).max(start);
            let out_2 = (end - slide_sec).max(start);
            (out_1, out_2, format!("between(t,{start},{end})"))
        };

        filters.push(generate_line_filter(
            line_1,
            &font_path_str,
            &y_top,
            line_1_in,
            line_1_out,
            &enable_expr,
        ));
        filters.push(generate_line_filter(
            line_2,
            &font_path_str,
            &y_bottom,
            line_2_in,
            line_2_out,
            &enable_expr,
        ));
    }

    let drawtext_and_scale_filter = format!("{BASE_SCALE_FILTER},{}", filters.join(","));

    let video_path = temp_dir.path().join(format!("{}.mp4", args.clip_id));

    let response = api_client
        .client
        .get(res.clip.url)
        .send()
        .await?
        .error_for_status()?;

    let mut file = tokio::fs::File::create(&video_path).await?;

    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        file.write_all(&chunk).await?;
    }

    run_ffmpeg_filter(&video_path, &args.output, &drawtext_and_scale_filter, pb)?;

    Ok(())
}
