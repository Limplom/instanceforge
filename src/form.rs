//! Formulare mit Dateien (`multipart/form-data`). `Multipart` liest, solange etwas ankommt, und hält alles im Speicher, bis
//! es ein Stück weitergeben kann. Fehlt das Ende der Kopfzeilen eines Felds, wären das bis zu 4 GB. Hier kommt der Inhalt
//! deshalb in kleinen Portionen, und zwischen zwei Stücken ist nur `MAX_HELD` erlaubt.
use axum::{
    body::{Body, BodyDataStream, Bytes},
    extract::{FromRequest, Multipart, Request, multipart::{Field, MultipartError, MultipartRejection}},
};
use futures_util::Stream;
use std::{io, pin::Pin, sync::{Arc, atomic::{AtomicUsize, Ordering}}, task::{Context, Poll, ready}, time::Duration};
use tokio::time::{Sleep, sleep};

const PORTION: usize = 256 << 10;
const MAX_HELD: usize = 2 << 20;
/// So lange darf nichts ankommen.
const WAIT: Duration = Duration::from_secs(120);

/// Bytes seit dem letzten weitergegebenen Stück.
type Held = Arc<AtomicUsize>;

pub struct Form { form: Multipart, held: Held }
pub struct Part<'a> { field: Field<'a>, held: Held }

impl<S: Send + Sync> FromRequest<S> for Form {
    type Rejection = MultipartRejection;
    async fn from_request(request: Request, state: &S) -> Result<Self, MultipartRejection> {
        let held = Held::default();
        let request = request.map(|b| Body::from_stream(Portions { body: b.into_data_stream(), held: held.clone(), now: 0, stalled: None, ended: false }));
        Ok(Self { form: Multipart::from_request(request, state).await?, held })
    }
}
impl Form {
    pub async fn next(&mut self) -> Result<Option<Part<'_>>, MultipartError> {
        self.held.store(0, Ordering::Relaxed);
        Ok(self.form.next_field().await?.map(|field| Part { field, held: self.held.clone() }))
    }
}
impl Part<'_> {
    pub fn name(&self) -> Option<&str> { self.field.name() }
    pub fn file_name(&self) -> Option<&str> { self.field.file_name() }
    pub async fn chunk(&mut self) -> Result<Option<Bytes>, MultipartError> {
        self.held.store(0, Ordering::Relaxed);
        self.field.chunk().await
    }
}

struct Portions { body: BodyDataStream, held: Held, now: usize, stalled: Option<Pin<Box<Sleep>>>, ended: bool }

impl Stream for Portions {
    type Item = Result<Bytes, axum::Error>;
    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        // Kurz absetzen, damit `Multipart` das Bisherige weitergibt, statt weiter zu sammeln
        if self.now >= PORTION {
            self.now = 0;
            cx.waker().wake_by_ref();
            return Poll::Pending;
        }
        // Erst nach der Pause: Auch ein einzelnes großes Stück darf noch durch
        if self.held.load(Ordering::Relaxed) > MAX_HELD { return Poll::Ready(Some(Err(axum::Error::new(io::Error::other("Kopfzeilen zu lang"))))); }
        match Pin::new(&mut self.body).poll_next(cx) {
            Poll::Pending => {
                ready!(self.stalled.get_or_insert_with(|| Box::pin(sleep(WAIT))).as_mut().poll(cx));
                Poll::Ready(Some(Err(axum::Error::new(io::Error::from(io::ErrorKind::TimedOut)))))
            }
            Poll::Ready(Some(Ok(data))) => {
                self.stalled = None;
                self.now += data.len();
                self.held.fetch_add(data.len(), Ordering::Relaxed);
                Poll::Ready(Some(Ok(data)))
            }
            // Vor dem Ende einmal absetzen: `Multipart` fragt am Anfang zweimal nach und hielte ein Formular sonst für
            // unvollständig, wenn Inhalt und Ende erst beim zweiten Mal da sind
            Poll::Ready(None) if !std::mem::replace(&mut self.ended, true) => {
                cx.waker().wake_by_ref();
                Poll::Pending
            }
            other => other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, extract::DefaultBodyLimit, routing::post};
    use futures_util::{StreamExt, stream};
    use tower::ServiceExt;

    const PIECE: usize = 64 << 10;

    /// Formular lesen, das mit `start` anfängt. Rückgabe: Größe des Inhalts, und wie viel dafür geholt wurde.
    async fn read(start: &str, pieces: usize, hang: bool) -> (Option<usize>, usize) {
        async fn size(mut form: Form) -> Result<String, MultipartError> {
            let mut size = 0;
            while let Some(mut part) = form.next().await? { while let Some(c) = part.chunk().await? { size += c.len(); } }
            Ok(size.to_string())
        }
        let pulled = Held::default();
        let p = pulled.clone();
        let data = stream::iter(0..pieces).map(move |_| { p.fetch_add(PIECE, Ordering::Relaxed); Bytes::from(vec![b'a'; PIECE]) });
        let end = if hang { stream::pending().boxed() } else { stream::iter([Bytes::from_static(b"\r\n--G--\r\n")]).boxed() };
        let body = stream::iter([Bytes::from(start.to_owned())]).chain(data).chain(end).map(Ok::<_, io::Error>);
        let request = Request::post("/").header("content-type", "multipart/form-data; boundary=G").body(Body::from_stream(body)).unwrap();
        let answer = Router::new().route("/", post(size)).layer(DefaultBodyLimit::disable()).oneshot(request).await.unwrap();
        let ok = answer.status().is_success();
        let text = axum::body::to_bytes(answer.into_body(), 1000).await.unwrap();
        (ok.then(|| String::from_utf8_lossy(&text).parse().unwrap()), pulled.load(Ordering::Relaxed))
    }

    #[tokio::test]
    async fn endless_headers_are_not_collected() {
        assert_eq!(read("--G\r\nContent-Disposition: form-data; name=\"a\"\r\n\r\n", 200, false).await, (Some(200 * PIECE), 200 * PIECE), "große Dateien gehen durch");
        for start in ["--G\r\nX: ", "--G\r\nContent-Disposition: form-data; name=\"a\"\r\n\r\nx\r\n--G\r\nX: "] {
            let (size, pulled) = read(start, 200, false).await;
            assert!(size.is_none() && pulled <= 2 * MAX_HELD, "{pulled}");
        }
    }

    /// Kommt alles auf einmal an, aber erst nach dem ersten Nachsehen, sähe `Multipart` nur das Ende.
    #[tokio::test]
    async fn small_forms_arriving_at_once_are_complete() {
        let mut late = true;
        let mut data = Some(Bytes::from_static(b"--G\r\nContent-Disposition: form-data; name=\"a\"\r\n\r\nx\r\n--G--\r\n"));
        let body = stream::poll_fn(move |cx| {
            if std::mem::take(&mut late) { cx.waker().wake_by_ref(); return Poll::Pending; }
            Poll::Ready(data.take().map(Ok::<_, io::Error>))
        });
        let request = Request::post("/").header("content-type", "multipart/form-data; boundary=G").body(Body::from_stream(body)).unwrap();
        let mut form = Form::from_request(request, &()).await.unwrap();
        let mut part = form.next().await.unwrap().unwrap();
        assert_eq!(part.chunk().await.unwrap().unwrap(), "x");
        assert!(part.chunk().await.unwrap().is_none());
        drop(part);
        assert!(form.next().await.unwrap().is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn stalled_transfers_end() {
        assert_eq!(read("--G\r\nContent-Disposition: form-data; name=\"a\"\r\n\r\n", 3, true).await.0, None);
    }
}
