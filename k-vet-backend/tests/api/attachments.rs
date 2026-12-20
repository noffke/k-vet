//! Attachment upload, delivery, thumbnails and dedup (T018).

// Integration tests may panic on unexpected results — that is how a test reports failure.
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
use crate::common;

use axum::http::{StatusCode, header};
use common::TestApp;

/// A small in-memory PNG so the thumbnail path is exercised for real.
fn png(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = Vec::new();
    let image = image::RgbImage::from_pixel(width, height, image::Rgb([20, 90, 70]));
    image::DynamicImage::ImageRgb8(image)
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .expect("encodes png");
    bytes
}

#[tokio::test]
async fn uploads_a_patient_file_with_reference_date_and_note() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let customer_id = common::seed_customer(&pool).await;
    let patient_id = common::seed_patient(&pool, customer_id).await;

    let response = app
        .post_multipart(
            "/api/attachments",
            "befund.png",
            "image/png",
            &png(600, 400),
            &[
                ("kind", "patient_file"),
                ("patient_id", &patient_id.to_string()),
                ("reference_date", "2026-05-04"),
                ("note", "Röntgenbild vom Vorbehandler"),
            ],
        )
        .await;

    assert_eq!(
        response.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&response.body)
    );
    let body = response.json();
    assert_eq!(body["kind"], "patient_file");
    assert_eq!(body["patient_id"], patient_id);
    assert_eq!(body["reference_date"], "2026-05-04");
    assert_eq!(body["note"], "Röntgenbild vom Vorbehandler");
    assert_eq!(
        body["has_thumbnail"], true,
        "images get a thumbnail at upload time"
    );
    assert_eq!(body["orig_name"], "befund.png");
    assert_eq!(body["mime_type"], "image/png");

    let sha256 = body["sha256"].as_str().expect("hash").to_owned();
    assert_eq!(sha256.len(), 64);
    let stored = app
        .attachments
        .path()
        .join(&sha256[0..2])
        .join(&sha256[2..4])
        .join(&sha256);
    assert!(
        stored.exists(),
        "content-addressed file exists at {}",
        stored.display()
    );
}

#[tokio::test]
async fn streams_content_and_thumbnail() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool).await;
    let content = png(800, 600);

    let uploaded = app
        .post_multipart("/api/attachments", "logo.png", "image/png", &content, &[])
        .await;
    let id = uploaded.id();

    let download = app.get(&format!("/api/attachments/{id}")).await;
    assert_eq!(download.status, StatusCode::OK);
    assert_eq!(download.body, content, "bytes come back unchanged");
    assert_eq!(
        download.header(header::CACHE_CONTROL),
        Some("private, max-age=31536000, immutable"),
        "content-addressed files are immutable"
    );
    assert!(download.header(header::ETAG).is_some());

    let thumbnail = app.get(&format!("/api/attachments/{id}/thumbnail")).await;
    assert_eq!(thumbnail.status, StatusCode::OK);
    assert_eq!(thumbnail.content_type.as_deref(), Some("image/jpeg"));
    let decoded = image::load_from_memory(&thumbnail.body).expect("thumbnail decodes");
    assert!(decoded.width() <= 320 && decoded.height() <= 320);
}

#[tokio::test]
async fn identical_content_is_stored_once() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let content = png(120, 120);

    let first = app
        .post_multipart("/api/attachments", "a.png", "image/png", &content, &[])
        .await;
    let second = app
        .post_multipart("/api/attachments", "b.png", "image/png", &content, &[])
        .await;

    assert_eq!(first.json()["sha256"], second.json()["sha256"]);
    assert_ne!(
        first.id(),
        second.id(),
        "both uploads keep their own metadata row"
    );

    let distinct_hashes: i64 = sqlx::query_scalar("SELECT count(DISTINCT sha256) FROM attachment")
        .fetch_one(&pool)
        .await
        .expect("count");
    assert_eq!(distinct_hashes, 1, "dedup for free");
}

#[tokio::test]
async fn non_image_uploads_have_no_thumbnail() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool).await;

    let uploaded = app
        .post_multipart(
            "/api/attachments",
            "laborbericht.pdf",
            "application/pdf",
            b"%PDF-1.7 not really a pdf",
            &[],
        )
        .await;

    assert_eq!(uploaded.json()["has_thumbnail"], false);
    let thumbnail = app
        .get(&format!("/api/attachments/{}/thumbnail", uploaded.id()))
        .await;
    assert_eq!(thumbnail.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn upload_without_a_file_part_is_rejected() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool).await;

    let response = app
        .send_raw(
            axum::http::Method::POST,
            "/api/attachments",
            "multipart/form-data; boundary=b",
            b"--b\r\nContent-Disposition: form-data; name=\"kind\"\r\n\r\nreferenced\r\n--b--\r\n"
                .to_vec(),
        )
        .await;

    assert_eq!(response.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn attachment_kind_shape_is_enforced_by_the_database() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool).await;

    // `patient_file` without a patient violates the kind-bound CHECK.
    let response = app
        .post_multipart(
            "/api/attachments",
            "x.png",
            "image/png",
            &png(10, 10),
            &[("kind", "patient_file")],
        )
        .await;

    assert_eq!(response.status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn unknown_attachment_is_a_404() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool).await;
    assert_eq!(
        app.get("/api/attachments/999").await.status,
        StatusCode::NOT_FOUND
    );
}

/// A photo straight from a phone's camera is several megabytes. Uploads are bounded by
/// `[storage] max_upload_mb` alone — axum's own 2 MB default for a multipart body refused
/// them with a 400 "Error parsing `multipart/form-data` request".
#[tokio::test]
async fn a_phone_photo_of_several_megabytes_is_accepted() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool).await;
    let photo = vec![0x5a_u8; 6 * 1024 * 1024];

    let response = app
        .post_multipart(
            "/api/attachments",
            "PXL_20261116.jpg",
            "image/jpeg",
            &photo,
            &[],
        )
        .await;

    assert_eq!(
        response.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&response.body)
    );
    assert_eq!(response.json()["size_bytes"], 6 * 1024 * 1024);
}

/// Over the configured limit the upload is refused as too large — 413, which the page can name
/// — and not as malformed.
#[tokio::test]
async fn an_upload_over_the_limit_is_too_large() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool).await;
    let limit = app.state.config.max_upload_bytes();
    let too_big = vec![0x5a_u8; limit + 1024];

    let response = app
        .post_multipart("/api/attachments", "huge.jpg", "image/jpeg", &too_big, &[])
        .await;

    assert_eq!(response.status, StatusCode::PAYLOAD_TOO_LARGE);
}

/// A file the vet attached to an animal can be deleted (2026-12-20): the row goes, and with it
/// the stored content — unless the same bytes hang elsewhere too, which keep theirs.
#[tokio::test]
async fn a_file_of_an_animal_can_be_deleted() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let customer_id = common::seed_customer(&pool).await;
    let patient_id = common::seed_patient(&pool, customer_id).await;
    let patient = patient_id.to_string();
    let file = |name: &'static str, content: Vec<u8>| {
        let app = &app;
        let patient = patient.clone();
        async move {
            app.post_multipart(
                "/api/attachments",
                name,
                "image/png",
                &content,
                &[("kind", "patient_file"), ("patient_id", &patient)],
            )
            .await
        }
    };

    let alone = file("einmal.png", png(101, 60)).await;
    let alone_sha = alone.json()["sha256"].as_str().expect("hash").to_owned();
    assert!(app.state.files.content_path(&alone_sha).exists());
    assert!(app.state.files.thumbnail_path(&alone_sha).exists());

    let deleted = app
        .delete(&format!("/api/attachments/{}", alone.id()))
        .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    assert_eq!(
        app.get(&format!("/api/attachments/{}", alone.id()))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    let listed = app
        .get(&format!("/api/patients/{patient_id}/files"))
        .await
        .json();
    assert_eq!(listed, serde_json::json!([]));
    assert!(
        !app.state.files.content_path(&alone_sha).exists(),
        "the content goes with its last row"
    );
    assert!(!app.state.files.thumbnail_path(&alone_sha).exists());

    // The same scan uploaded twice: deleting one keeps the other whole.
    let twice = png(102, 60);
    let first = file("doppelt.png", twice.clone()).await;
    let second = file("doppelt-2.png", twice).await;
    app.delete(&format!("/api/attachments/{}", first.id()))
        .await;
    let kept = app.get(&format!("/api/attachments/{}", second.id())).await;
    assert_eq!(kept.status, StatusCode::OK);
    assert!(!kept.body.is_empty());
}

/// What the app keeps for itself — an invoice PDF, the logo, a photo — is not a file to delete;
/// an unknown id is not found.
#[tokio::test]
async fn only_files_of_an_animal_or_a_visit_can_be_deleted() {
    let db = common::database().await;
    let pool = db.pool();
    let app = TestApp::new(pool.clone()).await;
    let referenced = app
        .post_multipart(
            "/api/attachments",
            "logo.png",
            "image/png",
            &png(80, 80),
            &[],
        )
        .await;
    let refused = app
        .delete(&format!("/api/attachments/{}", referenced.id()))
        .await;
    assert_eq!(refused.status, StatusCode::CONFLICT);
    assert_eq!(
        app.get(&format!("/api/attachments/{}", referenced.id()))
            .await
            .status,
        StatusCode::OK,
        "still there"
    );
    assert_eq!(
        app.delete("/api/attachments/999999").await.status,
        StatusCode::NOT_FOUND
    );
}
