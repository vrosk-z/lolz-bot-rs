use lolz_bot::lolz::{LolzClient, LolzError};
use mockito::{Matcher, Server};
use secrecy::SecretString;

fn client_for(server: &Server) -> LolzClient {
    LolzClient::new(SecretString::from("test-token".to_owned()), &server.url()).expect("client")
}

#[tokio::test]
async fn lists_threads_and_sends_bearer_token() {
    let mut server = Server::new_async().await;
    let mock = server
        .mock("GET", "/threads")
        .match_query(Matcher::AllOf(vec![
            Matcher::UrlEncoded("forum_id".into(), "1039".into()),
            Matcher::UrlEncoded("page".into(), "1".into()),
            Matcher::UrlEncoded("limit".into(), "20".into()),
        ]))
        .match_header("authorization", Matcher::Exact("Bearer test-token".to_owned()))
        .with_status(200)
        .with_body(
            r#"{"threads":[{"thread_id":123,"node_id":1039,"title":"Hello","user_id":7,"username":"bob","view_url":"https://lolz.team/threads/123/","sticky":false,"discussion_open":true,"discussion_state":"visible","last_bump_date":1000,"last_post_id":55,"last_post_date":1000,"reply_count":2,"view_count":10,"bump":{"can":false,"available_count":0,"error":"wait","next_available_time":2000}}]}"#,
        )
        .create_async()
        .await;

    let threads = client_for(&server)
        .list_threads(1039, 1, 20)
        .await
        .expect("list");
    assert_eq!(threads.len(), 1);
    assert_eq!(threads[0].thread_id, 123);
    assert_eq!(threads[0].title, "Hello");
    assert_eq!(
        threads[0].bump.as_ref().expect("bump").next_available_time,
        Some(2000)
    );
    mock.assert_async().await;
}

#[tokio::test]
async fn fetches_posts_in_descending_order() {
    let mut server = Server::new_async().await;
    let mock = server
        .mock("GET", "/posts")
        .match_query(Matcher::AllOf(vec![
            Matcher::UrlEncoded("thread_id".into(), "123".into()),
            Matcher::UrlEncoded("order".into(), "post_date".into()),
            Matcher::UrlEncoded("direction".into(), "desc".into()),
            Matcher::UrlEncoded("limit".into(), "20".into()),
        ]))
        .with_status(200)
        .with_body(
            r#"{"posts":[{"post_id":10,"thread_id":123,"user_id":1,"username":"a","post_date":500,"message_plain_text":"reply","is_first_post":false}]}"#,
        )
        .create_async()
        .await;

    let posts = client_for(&server).get_posts(123, 20).await.expect("posts");
    assert_eq!(posts.len(), 1);
    assert_eq!(posts[0].post_id, 10);
    assert_eq!(posts[0].plain_text(), "reply");
    mock.assert_async().await;
}

#[tokio::test]
async fn bumps_thread_with_post() {
    let mut server = Server::new_async().await;
    let mock = server
        .mock("POST", "/threads/123/bump")
        .match_header(
            "authorization",
            Matcher::Exact("Bearer test-token".to_owned()),
        )
        .with_status(200)
        .with_body(r#"{"status":"ok","message":"Thread bumped"}"#)
        .create_async()
        .await;

    let response = client_for(&server).bump_thread(123).await.expect("bump");
    assert_eq!(response.status, "ok");
    mock.assert_async().await;
}

#[tokio::test]
async fn maps_api_errors_without_leaking_token() {
    let mut server = Server::new_async().await;
    let _forbidden = server
        .mock("GET", "/threads/1")
        .with_status(403)
        .with_body(r#"{"errors":["no access"]}"#)
        .create_async()
        .await;
    let _limited = server
        .mock("GET", "/threads/2")
        .with_status(429)
        .with_header("retry-after", "7")
        .with_body(r#"{"errors":["slow down"]}"#)
        .create_async()
        .await;
    let _bad = server
        .mock("GET", "/threads/3")
        .with_status(400)
        .with_body(r#"{"errors":["cooldown"]}"#)
        .create_async()
        .await;
    let _unauthorized = server
        .mock("GET", "/threads/4")
        .with_status(401)
        .with_body(r#"{"errors":["token"]}"#)
        .create_async()
        .await;
    let _malformed = server
        .mock("GET", "/threads/5")
        .with_status(200)
        .with_body("not json")
        .create_async()
        .await;

    let client = client_for(&server);
    let forbidden = client.get_thread(1).await.expect_err("403");
    assert!(matches!(forbidden, LolzError::Forbidden { .. }));
    assert!(!forbidden.to_string().contains("test-token"));

    let limited = client.get_thread(2).await.expect_err("429");
    assert_eq!(
        limited,
        LolzError::RateLimited {
            retry_after_sec: Some(7)
        }
    );

    let bad = client.get_thread(3).await.expect_err("400");
    match bad {
        LolzError::BadRequest { errors } => assert!(errors.contains("cooldown")),
        other => panic!("unexpected error: {other:?}"),
    }

    assert_eq!(
        client.get_thread(4).await.expect_err("401"),
        LolzError::Unauthorized
    );
    assert_eq!(
        client.get_thread(5).await.expect_err("decode"),
        LolzError::Decode
    );
}

#[tokio::test]
async fn check_accepts_minimal_read() {
    let mut server = Server::new_async().await;
    let mock = server
        .mock("GET", "/threads")
        .match_query(Matcher::UrlEncoded("limit".into(), "1".into()))
        .with_status(200)
        .with_body(r#"{"threads":[]}"#)
        .create_async()
        .await;
    client_for(&server).check().await.expect("check ok");
    mock.assert_async().await;
}

#[tokio::test]
async fn rechecks_rate_limit_after_sleeping() {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    let mut server = Server::new_async().await;
    let mock = server
        .mock("GET", "/threads/1")
        .with_status(200)
        .with_header("x-ratelimit-remaining", "0")
        .with_header("x-ratelimit-reset", "1")
        .with_body(r#"{"thread":{"thread_id":1,"node_id":1039,"title":"T","view_url":"https://lolz.team/threads/1/"}}"#)
        .expect(2)
        .create_async()
        .await;
    let client = Arc::new(client_for(&server));
    let started = Instant::now();
    let (first, second) = tokio::join!(client.get_thread(1), client.get_thread(1));
    first.expect("first");
    second.expect("second");
    let elapsed = started.elapsed();
    assert!(
        elapsed >= Duration::from_millis(800),
        "sleeping request ignored updated rate limit: {elapsed:?}"
    );
    mock.assert_async().await;
}
