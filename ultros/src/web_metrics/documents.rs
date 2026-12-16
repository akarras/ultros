//! HTML timing on successful document GETs during the same-origin beta.
//! Measure the body at the origin. The proxy and browser can buffer it later.
use std::{
    pin::Pin,
    task::{Context, Poll},
    time::Instant,
};

use axum::body::{Body, Bytes};
use http_body::{Body as HttpBody, Frame, SizeHint};

#[derive(Clone)]
pub(crate) struct DocumentSample {
    screen: &'static str,
    mode: &'static str,
    pub(crate) dashboard: Option<crate::topcoat::rollout::Observation>,
}

impl DocumentSample {
    pub(crate) fn new(path: &str, selected: bool, server_only: bool) -> Self {
        let mode = if server_only {
            "server"
        } else if selected {
            "full"
        } else {
            "classic"
        };
        Self {
            screen: crate::topcoat::screen(path),
            mode,
            dashboard: None,
        }
    }

    pub(super) fn not_delivered(self, status: axum::http::StatusCode, start: Instant) {
        if let Some(obs) = self.dashboard {
            let outcome = if status.is_redirection() {
                "redirect"
            } else {
                "http_error"
            };
            obs.finish(outcome, 0, start.elapsed());
        }
    }

    pub(super) fn observe(&self, inner: Body, start: Instant) -> Body {
        Body::new(DocumentBody {
            inner,
            start,
            sample: self.clone(),
            bytes: 0,
            finished: false,
        })
    }
}

struct DocumentBody {
    inner: Body,
    start: Instant,
    sample: DocumentSample,
    bytes: u64,
    finished: bool,
}

impl DocumentBody {
    fn finish(&mut self, outcome: &'static str) {
        if self.finished {
            return;
        }
        self.finished = true;
        let DocumentSample { screen, mode, .. } = self.sample;
        if let Some(obs) = &self.sample.dashboard {
            obs.finish(outcome, self.bytes, self.start.elapsed());
        }
        metrics::counter!("ultros_document_responses_total","screen"=>screen,"mode"=>mode,"outcome"=>outcome).increment(1);
        if outcome == "complete" {
            metrics::counter!("ultros_document_html_bytes_total","screen"=>screen,"mode"=>mode)
                .increment(self.bytes);
            metrics::histogram!("ultros_document_complete_seconds","screen"=>screen,"mode"=>mode)
                .record(self.start.elapsed().as_secs_f64());
        }
    }
}

impl HttpBody for DocumentBody {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Self::Error>>> {
        let this = self.get_mut();
        let frame = Pin::new(&mut this.inner).poll_frame(cx);
        match &frame {
            Poll::Ready(Some(Ok(frame))) => {
                if let Some(data) = frame.data_ref().filter(|d| !d.is_empty()) {
                    if this.bytes == 0 {
                        let DocumentSample { screen, mode, .. } = this.sample;
                        metrics::histogram!("ultros_document_first_chunk_seconds","screen"=>screen,"mode"=>mode)
                            .record(this.start.elapsed().as_secs_f64());
                    }
                    this.bytes += data.len() as u64;
                }
                if this.inner.is_end_stream() {
                    this.finish("complete");
                }
            }
            Poll::Ready(Some(Err(_))) => this.finish("error"),
            Poll::Ready(None) => this.finish("complete"),
            Poll::Pending => {}
        }
        frame
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

impl Drop for DocumentBody {
    fn drop(&mut self) {
        // A disconnected reader can leave the inner DrainOnDrop running.
        // Count the interruption separately from successfully served pages.
        self.finish(if self.inner.is_end_stream() {
            "complete"
        } else {
            "dropped"
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::BodyExt;
    use metrics_exporter_prometheus::PrometheusBuilder;

    #[test]
    fn labels_ignore_route_parameters_and_split_full_from_classic() {
        for id in 0..100 {
            let path = format!("/item/private-{id}/123");
            let sample = DocumentSample::new(&path, true, true);
            assert_eq!((sample.screen, sample.mode), ("item", "server"));
            assert_eq!(DocumentSample::new(&path, true, false).mode, "full");
            assert_eq!(DocumentSample::new(&path, false, false).mode, "classic");
        }
        assert_eq!(
            crate::topcoat::screen("/scrip-sources/Gilgamesh"),
            "analyzer"
        );
        assert_eq!(crate::topcoat::screen("/list/42"), "lists");
        assert_eq!(crate::topcoat::screen("/arbitrary-name"), "other");
    }

    #[test]
    fn observes_first_data_and_completion_without_consuming_or_collecting_frames() {
        let recorder = PrometheusBuilder::new().build_recorder();
        metrics::with_local_recorder(&recorder, || {
            futures::executor::block_on(async {
                let sample = DocumentSample::new("/item/private-123/456", true, true);
                let frames =
                    futures::stream::iter(["", "early", "late"].map(Ok::<_, std::io::Error>));
                let mut body = sample.observe(Body::from_stream(frames), Instant::now());
                for expected in ["", "early", "late"] {
                    let frame = body.frame().await.unwrap().unwrap().into_data().unwrap();
                    assert_eq!(frame, expected);
                }
                assert!(body.frame().await.is_none());
                drop(body);
                let frames =
                    futures::stream::iter([Err::<Bytes, _>(std::io::Error::other("failure"))]);
                let mut failed = sample.observe(Body::from_stream(frames), Instant::now());
                assert!(failed.frame().await.unwrap().is_err());
                let dropped = sample.observe(Body::from("not polled"), Instant::now());
                assert_eq!(dropped.size_hint().exact(), Some(10));
                drop(dropped);
            })
        });
        let text = recorder.handle().render();
        for outcome in ["complete", "error", "dropped"] {
            assert!(
                text.lines()
                    .any(|s| s.starts_with("ultros_document_responses_total{")
                        && s.contains(&format!("outcome=\"{outcome}\""))
                        && s.ends_with(" 1")),
                "{text}"
            );
        }
        for (name, value) in [
            ("html_bytes_total", 9),
            ("first_chunk_seconds_count", 1),
            ("complete_seconds_count", 1),
        ] {
            assert!(
                text.lines()
                    .any(|s| s.starts_with(&format!("ultros_document_{name}{{"))
                        && s.ends_with(&format!(" {value}"))),
                "{text}"
            );
        }
        assert!(!text.contains("private"));
    }
}
