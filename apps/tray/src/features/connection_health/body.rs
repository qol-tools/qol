use std::fs::File;
use std::io::Write;

use super::{failure, shared, Shared, Watch};

pub struct ObservedBody {
    response: reqwest::Response,
    watch: Watch,
}

pub fn observe_body(response: reqwest::Response) -> ObservedBody {
    ObservedBody::on(shared(), response)
}

impl ObservedBody {
    pub(super) fn on(shared: &'static Shared, response: reqwest::Response) -> Self {
        Self {
            response,
            watch: Watch::begin(shared),
        }
    }

    pub async fn chunk(&mut self) -> reqwest::Result<Option<impl AsRef<[u8]>>> {
        let chunk = self.response.chunk().await;
        match &chunk {
            Ok(Some(_)) => self.watch.progress(),
            Ok(None) => self.watch.end(None),
            Err(error) => self.watch.end(failure(error)),
        }
        chunk
    }

    pub async fn bytes(mut self) -> reqwest::Result<Vec<u8>> {
        let mut body = Vec::new();
        while let Some(chunk) = self.chunk().await? {
            body.extend_from_slice(chunk.as_ref());
        }
        Ok(body)
    }

    pub async fn save(
        mut self,
        file: &mut File,
        mut on_percent: impl FnMut(u8),
    ) -> anyhow::Result<()> {
        let total = self.response.content_length();
        let mut downloaded: u64 = 0;
        let mut last_percent: u8 = 0;
        while let Some(chunk) = self.chunk().await? {
            let chunk = chunk.as_ref();
            file.write_all(chunk)?;
            downloaded += chunk.len() as u64;
            let percent = total
                .map(|t| ((downloaded * 100) / t).min(100) as u8)
                .unwrap_or(0);
            if percent != last_percent {
                on_percent(percent);
                last_percent = percent;
            }
        }
        file.sync_all()?;
        Ok(())
    }
}
