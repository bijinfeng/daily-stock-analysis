//! Identity boundaries tested through the real dispatcher and SQLite persistence.
use std::sync::Arc;

use async_trait::async_trait;
use bot_core::{BotBackend, BotDispatcher, BotError, BotMessage};
use dsa_service_storage::Database;

struct SessionEcho;

#[async_trait]
impl BotBackend for SessionEcho {
    fn chat_available(&self) -> bool {
        true
    }

    async fn quote(&self, _: &str) -> Result<String, BotError> {
        unreachable!()
    }

    async fn analyze(&self, _: &str) -> Result<String, BotError> {
        unreachable!()
    }

    async fn chat(&self, session_id: &str, _: &str) -> Result<String, BotError> {
        Ok(session_id.to_owned())
    }
}

fn database() -> Arc<Database> {
    let db = Arc::new(Database::in_memory().unwrap());
    db.migrate().unwrap();
    db
}

fn dispatcher(db: &Arc<Database>) -> BotDispatcher {
    BotDispatcher::new(db.clone(), Arc::new(SessionEcho))
}

fn message(platform: &str, user: &str, room: &str, id: &str, text: &str) -> BotMessage {
    BotMessage::new(platform, room, text)
        .with_user(user)
        .with_message_id(id)
        .with_chat_type("group")
}

fn contents(db: &Database, session_id: &str) -> Vec<String> {
    let conn = db.connection().unwrap();
    let mut statement = conn
        .prepare("SELECT content FROM conversation_messages WHERE session_id = ?1 ORDER BY id")
        .unwrap();
    statement
        .query_map([session_id], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

#[tokio::test]
async fn same_group_users_have_separate_backend_sessions_and_history() {
    let db = database();
    let dispatcher = dispatcher(&db);
    let alice = dispatcher
        .dispatch(message(
            "feishu_stream",
            "alice",
            "room",
            "a",
            "alice secret",
        ))
        .await
        .unwrap()
        .unwrap();
    let bob = dispatcher
        .dispatch(message("feishu_stream", "bob", "room", "b", "bob secret"))
        .await
        .unwrap()
        .unwrap();

    assert_ne!(
        alice.text, bob.text,
        "same-group users must receive distinct backend session IDs"
    );
    assert_eq!(
        contents(&db, &alice.text),
        vec!["alice secret", alice.text.as_str()]
    );
    assert_eq!(
        contents(&db, &bob.text),
        vec!["bob secret", bob.text.as_str()]
    );
    for (user, reply, secret) in [
        ("alice", &alice, "alice secret"),
        ("bob", &bob, "bob secret"),
    ] {
        assert_eq!(
            dispatcher
                .sessions()
                .session_for("feishu_stream", user, "room")
                .unwrap()
                .as_deref(),
            Some(reply.text.as_str())
        );
        let history = dispatcher
            .sessions()
            .history("feishu_stream", user, "room", 10)
            .unwrap();
        assert_eq!(
            history
                .iter()
                .map(|entry| entry.content.as_str())
                .collect::<Vec<_>>(),
            vec![secret, reply.text.as_str()]
        );
        assert_eq!(
            history
                .iter()
                .map(|entry| entry.role.as_str())
                .collect::<Vec<_>>(),
            vec!["user", "assistant"]
        );
    }
}

#[tokio::test]
async fn same_message_id_from_two_users_is_not_a_replay() {
    let db = database();
    let dispatcher = dispatcher(&db);
    assert!(
        dispatcher
            .dispatch(message(
                "feishu_stream",
                "alice",
                "room",
                "shared-id",
                "first"
            ))
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        dispatcher
            .dispatch(message(
                "feishu_stream",
                "bob",
                "room",
                "shared-id",
                "second"
            ))
            .await
            .unwrap()
            .is_some(),
        "one user's message ID must not suppress another user's message"
    );
}

#[tokio::test]
async fn identity_components_cannot_collide_at_delimiters() {
    let db = database();
    let dispatcher = dispatcher(&db);
    let identities = [
        ("platform", "user", "part:room"),
        ("platform:part", "user", "room"),
        ("platform", "user:part", "room"),
        ("platform", "user", "room"),
        ("platform", "user:", "room"),
        ("platform", "user", ":room"),
        ("platform", "user\"[,]", "room"),
        ("platform", "user", "\"[,]room"),
        ("platform", " user", "room"),
        ("platform ", "user", "room"),
        ("platform", "user", " room"),
    ];
    let mut sessions = std::collections::HashSet::new();
    for (platform, user, room) in identities {
        let reply = dispatcher
            .dispatch(message(platform, user, room, "", "hello"))
            .await
            .unwrap()
            .unwrap();
        assert!(
            sessions.insert(reply.text),
            "distinct identity tuple must not reuse a backend session"
        );
    }
}

#[tokio::test]
async fn platform_and_group_boundaries_are_isolated() {
    let db = database();
    let dispatcher = dispatcher(&db);
    let mut sessions = std::collections::HashSet::new();
    for (platform, room) in [
        ("feishu_stream", "one"),
        ("feishu_stream", "two"),
        ("discord", "one"),
    ] {
        let reply = dispatcher
            .dispatch(message(platform, "alice", room, "shared-id", "hello"))
            .await
            .unwrap()
            .unwrap();
        assert!(sessions.insert(reply.text));
    }
}

#[tokio::test]
async fn replay_is_suppressed_after_dispatcher_recreation() {
    let db = database();
    let original = message("feishu_stream", "alice", "room", "message-1", "hello");
    let reply = dispatcher(&db)
        .dispatch(original.clone())
        .await
        .unwrap()
        .unwrap();
    assert!(dispatcher(&db).dispatch(original).await.unwrap().is_none());
    assert_eq!(contents(&db, &reply.text).len(), 2);
}

#[tokio::test]
async fn legacy_group_history_is_not_implicitly_imported() {
    let db = database();
    {
        let conn = db.connection().unwrap();
        conn.execute("INSERT INTO conversation_sessions (id, title, kind, created_at, updated_at) VALUES ('bot:feishu_stream:room', 'legacy', 'bot', '2027-01-01', '2027-01-01')", []).unwrap();
        conn.execute("INSERT INTO conversation_messages (session_id, role, content, created_at) VALUES ('bot:feishu_stream:room', 'user', 'legacy private text', '2027-01-01')", []).unwrap();
    }
    let sessions = dispatcher(&db);
    assert!(
        sessions
            .sessions()
            .session_for("feishu_stream", "alice", "room")
            .unwrap()
            .is_none()
    );
    assert!(
        sessions
            .sessions()
            .history("feishu_stream", "alice", "room", 10)
            .unwrap()
            .is_empty()
    );
    let reply = sessions
        .dispatch(message(
            "feishu_stream",
            "alice",
            "room",
            "new",
            "new private text",
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        contents(&db, &reply.text),
        vec!["new private text", reply.text.as_str()],
        "user-scoped session must not read shared legacy history"
    );
    assert_eq!(
        contents(&db, "bot:feishu_stream:room"),
        vec!["legacy private text"]
    );
}

#[tokio::test]
async fn missing_feishu_identity_fails_closed_without_persistence() {
    let db = database();
    let dispatcher = dispatcher(&db);
    for (user, room) in [
        ("", "room"),
        (" \t", "room"),
        ("alice", ""),
        ("alice", " \n"),
    ] {
        assert!(
            matches!(
                dispatcher
                    .dispatch(message("feishu_stream", user, room, "id", "hello"))
                    .await,
                Err(BotError::InvalidEvent(_))
            ),
            "Feishu requires both a user and chat identity"
        );
    }
    let conn = db.connection().unwrap();
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM conversation_sessions", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(count, 0);
}

#[tokio::test]
async fn intentionally_anonymous_other_platform_messages_still_work() {
    let db = database();
    let reply = dispatcher(&db)
        .dispatch(BotMessage::new("test", "room", "hello"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        contents(&db, &reply.text),
        vec!["hello", reply.text.as_str()]
    );
}
