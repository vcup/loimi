use axum::{Router, http::header, routing::get};

const ASSETS: &[(&str, &str, &[u8])] = include!(concat!(env!("OUT_DIR"), "/assets.rs"));

pub(crate) fn routes() -> Router<crate::api::AppState> {
    let mut router = Router::new();
    for &(url, mime, bytes) in ASSETS {
        let handler = get(move || async move {
            (
                [
                    (header::CONTENT_TYPE, mime),
                    (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                    (header::X_FRAME_OPTIONS, "DENY"),
                    (header::CACHE_CONTROL, "no-cache"),
                ],
                bytes,
            )
        });
        if url == "/index.html" {
            for page in [
                "/",
                "/overview",
                "/wan",
                "/lan",
                "/network/interfaces",
                "/dns/resolve",
                "/operations/{id}",
            ] {
                router = router.route(page, handler.clone());
            }
        }
        router = router.route(url, handler);
    }
    router
}
