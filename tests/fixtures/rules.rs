// Fixture for the builtin ast-grep rules. Lines marked HIT must match, NO must not.
fn app() {
    let r = Router::new()
        .route("/tasks/:id", get(show)) // HIT axum-path-syntax
        .route("/files/*rest", get(files)) // HIT axum-path-syntax
        .route("/tasks/{id}", get(ok)) // NO
        .nest("/api/:version", api()); // HIT axum-path-syntax
    let l = Routes::new().add("/verify/:token", get(verify)); // HIT axum-path-syntax
    let s = map.get("a:b/:c"); // NO
    let q = sqlx::query!("INSERT INTO t (v) VALUES (?) RETURNING id", v).fetch_one(&pool); // HIT sqlx-sqlite-fetch-returning
    let k = sqlx::query_as::<_, T>(r#"update t set v = ? where id = ? returning *"#).bind(v).fetch_optional(&pool); // HIT sqlx-sqlite-fetch-returning
    let fine = sqlx::query("SELECT id FROM t").fetch_one(&pool); // NO
    let fine2 = sqlx::query("INSERT INTO t (v) VALUES (?) RETURNING id").fetch_all(&pool); // NO
}
