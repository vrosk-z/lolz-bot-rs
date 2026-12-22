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
async fn private_conversation_endpoints_match_openapi_contract() {
    let mut server = Server::new_async().await;
    let list_mock = server
        .mock("GET", "/conversations")
        .match_query(Matcher::AllOf(vec![
            Matcher::UrlEncoded("page".into(), "1".into()),
            Matcher::UrlEncoded("limit".into(), "10".into()),
        ]))
        .match_header("authorization", Matcher::Exact("Bearer test-token".to_owned()))
        .with_status(200)
        .with_body(
            r#"{"conversations":[{"conversation_id":12,"conversation_title":"Deal","creator_user_id":1,"creator_username":"me","conversation_create_date":100,"conversation_update_date":200,"conversation_last_read_date":150,"conversation_online_count":1,"is_starred":0,"is_group":0,"is_unread":1,"conversation_message_count":3,"conversation_is_new":true,"conversation_is_open":true,"conversation_is_deleted":false,"recipient":{"user_id":9,"username":"buyer"},"recipients":[],"links":{"permalink":"https://lolz.team/conversations/12/","detail":"","messages":"","avatar":""}}]}"#,
        )
        .create_async()
        .await;
    let list = client_for(&server)
        .list_conversations(1, 10)
        .await
        .expect("list conversations");
    list_mock.assert_async().await;
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].conversation_id, 12);
    assert_eq!(list[0].display_title(), "Deal");
    assert!(list[0].is_unread_now());
    assert!(!list[0].is_group_chat());
    assert_eq!(list[0].public_url(), "https://lolz.team/conversations/12/");

    let conversation_mock = server
        .mock("GET", "/conversations/12")
        .with_status(200)
        .with_body(
            r#"{"conversation":{"conversation_id":12,"conversation_title":"","recipient":{"user_id":9,"username":"buyer"},"links":{"permalink":""}}}"#,
        )
        .create_async()
        .await;
    let conversation = client_for(&server)
        .get_conversation(12)
        .await
        .expect("get conversation")
        .expect("conversation");
    conversation_mock.assert_async().await;
    assert_eq!(conversation.display_title(), "buyer");
    assert_eq!(
        conversation.public_url(),
        "https://lolz.team/conversations/12/"
    );

    let messages_mock = server
        .mock("GET", "/conversations/12/messages")
        .match_query(Matcher::AllOf(vec![
            Matcher::UrlEncoded("page".into(), "1".into()),
            Matcher::UrlEncoded("limit".into(), "20".into()),
            Matcher::UrlEncoded("order".into(), "natural_reverse".into()),
        ]))
        .with_status(200)
        .with_body(
            r#"{"messages":[{"message_id":31,"conversation_id":12,"creator_user_id":9,"creator_username":"buyer","message_create_date":300,"message_is_unread":1,"message_is_system":false,"message_body":"raw","message_body_plain_text":"plain"}],"messages_total":1,"links":{},"system_info":{}}"#,
        )
        .create_async()
        .await;
    let messages = client_for(&server)
        .get_conversation_messages(12, 1, 20, "natural_reverse")
        .await
        .expect("messages");
    messages_mock.assert_async().await;
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].plain_text(), "plain");
    assert_eq!(messages[0].message_create_date, 300);
    assert_eq!(messages[0].message_is_unread, 1);

    let send_mock = server
        .mock("POST", "/conversations/12/messages")
        .match_header(
            "content-type",
            Matcher::Regex("application/json".into()),
        )
        .match_body(Matcher::Json(serde_json::json!({
            "message_body": "hello",
            "reply_message_id": 31
        })))
        .with_status(200)
        .with_body(
            r#"{"message":{"message_id":32,"conversation_id":12,"creator_user_id":1,"creator_username":"me","message_create_date":400,"message_is_unread":0,"message_is_system":false,"message_body":"hello","message_body_plain_text":"hello"},"system_info":{}}"#,
        )
        .create_async()
        .await;
    let sent = client_for(&server)
        .send_conversation_message(12, "hello", Some(31))
        .await
        .expect("send")
        .expect("message");
    send_mock.assert_async().await;
    assert_eq!(sent.message_id, 32);
    assert_eq!(sent.plain_text(), "hello");

    let start_mock = server
        .mock("POST", "/conversations/start")
        .match_body(Matcher::Json(serde_json::json!({"user_id": 9})))
        .with_status(200)
        .with_body(r#"{"conversation":{"conversation_id":12,"conversation_title":"Deal"},"system_info":{}}"#)
        .create_async()
        .await;
    let started = client_for(&server)
        .start_conversation(9)
        .await
        .expect("start");
    start_mock.assert_async().await;
    assert_eq!(started.conversation_id, 12);

    let read_mock = server
        .mock("POST", "/conversations/12/read")
        .with_status(200)
        .with_body(r#"{"status":"ok","message":"Changes Saved","system_info":{}}"#)
        .create_async()
        .await;
    client_for(&server)
        .mark_conversation_read(12)
        .await
        .expect("read");
    read_mock.assert_async().await;

    let find_mock = server
        .mock("GET", "/users/find")
        .match_query(Matcher::UrlEncoded("username".into(), "buyer".into()))
        .with_status(200)
        .with_body(r#"{"users":[{"user_id":9,"username":"buyer"}],"system_info":{}}"#)
        .create_async()
        .await;
    let users = client_for(&server).find_users("buyer").await.expect("find");
    find_mock.assert_async().await;
    assert_eq!(users.len(), 1);
    assert_eq!(users[0].user_id, 9);
}

#[tokio::test]
async fn maps_conversation_forbidden_error_without_token() {
    let mut server = Server::new_async().await;
    let _forbidden = server
        .mock("GET", "/conversations")
        .match_query(Matcher::Any)
        .with_status(403)
        .with_body(r#"{"errors":["no conversate scope"]}"#)
        .create_async()
        .await;
    let error = client_for(&server)
        .list_conversations(1, 10)
        .await
        .expect_err("403");
    assert!(matches!(error, LolzError::Forbidden { .. }));
    assert!(!error.to_string().contains("test-token"));
}
