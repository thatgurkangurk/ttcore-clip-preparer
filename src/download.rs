use crate::api::client::ApiClient;
use crate::config::Config;
use anyhow::{Context, Result};
use convert_case::{Case, Casing};
use futures_util::StreamExt;
use futures_util::stream;
use indicatif::{MultiProgress, ProgressBar, ProgressStyle};
use reqwest::Url;
use serde::Deserialize;
use serde::Serialize;
use std::borrow::Cow;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tempfile::TempDir;
use tokio::io::AsyncWriteExt;

const DEFAULT_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

#[derive(Serialize, Deserialize, Clone)]
pub struct UserInfo<'a> {
    pub user_id: Cow<'a, str>,
    pub display_name: Cow<'a, str>,
    pub username: Cow<'a, str>,
}

async fn send_get_with_retry(
    client: &reqwest::Client,
    url: &str,
    max_attempts: usize,
) -> Result<reqwest::Response> {
    let mut last_err = None;

    for attempt in 1..=max_attempts {
        let req = client
            .get(url)
            .header(reqwest::header::USER_AGENT, DEFAULT_USER_AGENT);

        match req.send().await {
            Ok(resp) => match resp.error_for_status() {
                Ok(ok_resp) => return Ok(ok_resp),
                Err(err)
                    if err
                        .status()
                        .is_some_and(|s| s.is_server_error() || s.as_u16() == 429) =>
                {
                    last_err =
                        Some(anyhow::Error::from(err).context("server returned retryable status"));
                }
                Err(err) => {
                    return Err(
                        anyhow::Error::from(err).context("server returned an error status code")
                    );
                }
            },
            Err(err) => {
                last_err = Some(anyhow::Error::from(err).context("failed to send HTTP request"));
            }
        }

        if attempt < max_attempts {
            let backoff = Duration::from_millis(300 * (1 << (attempt - 1)));
            tokio::time::sleep(backoff).await;
        }
    }

    Err(last_err.unwrap_or_else(|| anyhow::anyhow!("failed to send HTTP request")))
}

pub async fn download_file_into_temp_dir(
    file_url: &Url,
    temp_dir: &TempDir,
    client: &reqwest::Client,
) -> Result<PathBuf> {
    let file_name = file_url
        .path_segments()
        .and_then(|mut segments| segments.next_back())
        .filter(|name| !name.is_empty())
        .unwrap_or("downloaded_file.tmp");

    let dest_path = temp_dir.path().join(file_name);

    let mut response = send_get_with_retry(client, file_url.as_str(), 3).await?;

    let mut dest_file = tokio::fs::File::create(&dest_path)
        .await
        .with_context(|| format!("failed to create file at {}", dest_path.display()))?;

    let write_res: Result<()> = async {
        while let Some(chunk) = response
            .chunk()
            .await
            .context("error reading response chunk")?
        {
            dest_file
                .write_all(&chunk)
                .await
                .context("failed to write chunk to disk")?;
        }
        dest_file.flush().await.context("failed to flush file")?;
        Ok(())
    }
    .await;

    if let Err(err) = write_res {
        let _ = tokio::fs::remove_file(&dest_path).await;
        return Err(err);
    }

    Ok(dest_path)
}

async fn download_clip(
    client: &reqwest::Client,
    clip: &crate::api::clips::Clip,
    video_id: &str,
    base_dir: &Path,
    multi: &MultiProgress,
) -> anyhow::Result<()> {
    let pb = multi.add(ProgressBar::new(0));
    pb.set_style(
        ProgressStyle::with_template(
            "{msg:30!} [{bar:40.green/white}] {bytes}/{total_bytes} ({bytes_per_sec}, {eta})",
        )?
        .progress_chars("=>-"),
    );
    pb.set_message(format!("Downloading {}", clip.title));

    let author_name = clip.overridden_profile_data.as_ref().map_or_else(
        || clip.creator.username.clone(),
        |profile| format!("profile__{}", profile.line1),
    );

    let author_snake = author_name.to_case(Case::Snake);
    let video_dir = base_dir.join(video_id).join(&author_snake).join("video");
    let info_path = base_dir
        .join(video_id)
        .join(&author_snake)
        .join("user_info.toml");

    let run_result: anyhow::Result<()> = async {
        tokio::fs::create_dir_all(&video_dir).await?;
        let user_info = clip.overridden_profile_data.as_ref().map_or_else(
            || UserInfo {
                user_id: Cow::Borrowed(clip.creator.id.as_str()),
                display_name: Cow::Borrowed(clip.creator.name.as_str()),
                username: Cow::Owned(format!("@{}", clip.creator.username)),
            },
            |profile| UserInfo {
                user_id: Cow::Owned(format!("profile_{}", profile.id)),
                display_name: Cow::Borrowed(profile.line1.as_str()),
                username: Cow::Borrowed(profile.line2.as_str()),
            },
        );

        let file_content =
            toml::to_string_pretty(&user_info).context("failed to serialise user info")?;

        let mut info_file = tokio::fs::File::create(&info_path).await?;
        info_file.write_all(file_content.as_bytes()).await?;

        let filename = clip
            .url
            .path_segments()
            .and_then(|mut segments| segments.next_back())
            .filter(|name| !name.is_empty())
            .unwrap_or("video.mp4");

        let path = video_dir.join(filename);

        let response = send_get_with_retry(client, clip.url.as_str(), 3).await?;

        if let Some(len) = response.content_length() {
            pb.set_length(len);
        }

        let mut file = tokio::fs::File::create(&path).await?;
        let mut stream = response.bytes_stream();

        let stream_res: anyhow::Result<()> = async {
            while let Some(chunk) = stream.next().await {
                let chunk = chunk?;
                file.write_all(&chunk).await?;
                pb.inc(chunk.len() as u64);
            }
            file.flush().await?;
            Ok(())
        }
        .await;

        if let Err(err) = stream_res {
            let _ = tokio::fs::remove_file(&path).await;
            return Err(err);
        }

        Ok(())
    }
    .await;

    match run_result {
        Ok(()) => {
            pb.finish_with_message(format!("Saved {}", clip.title));
            Ok(())
        }
        Err(err) => {
            pb.finish_with_message(format!("Failed {}", clip.title));
            Err(err)
        }
    }
}

/// downloads selected files from ttcore.gurkz.me
///
/// selected in this case means the ones marked on the frontend as "selected"
pub async fn download_selected_files(
    video_id: &str,
    config: &Config,
    api_client: &ApiClient,
) -> Result<()> {
    let client = Arc::new(api_client.client.clone());
    let base_dir = Arc::new(config.fs.out_dir.clone());

    let selected_clips = api_client
        .list_selected_clips_for_video(video_id, true)
        .await
        .context("failed to fetch clips")?
        .clips;

    let total_files = selected_clips.len() as u64;
    let multi = Arc::new(MultiProgress::new());

    let overall_pb = multi.add(ProgressBar::new(total_files));
    overall_pb.set_style(
        ProgressStyle::with_template(
            "[{elapsed_precise}] {bar:40.cyan/blue} {pos}/{len} files ({eta})",
        )?
        .progress_chars("##-"),
    );

    let video_id_owned = video_id.to_string();

    stream::iter(selected_clips)
        .for_each_concurrent(3, |clip| {
            let client = Arc::clone(&client);
            let base_dir = Arc::clone(&base_dir);
            let multi = Arc::clone(&multi);
            let overall_pb = overall_pb.clone();
            let video_id = video_id_owned.clone();

            async move {
                match download_clip(&client, &clip, &video_id, &base_dir, &multi).await {
                    Ok(()) => overall_pb.inc(1),
                    Err(e) => eprintln!("Failed to download {}: {e:#}", clip.title),
                }
            }
        })
        .await;

    overall_pb.finish_with_message("All downloads complete");

    Ok(())
}
