use argon2::password_hash::rand_core::OsRng;
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use axum::extract::{FromRequestParts, Path, State};
use axum::http::request::Parts;
use axum::Json;
use axum_extra::extract::cookie::{Cookie, CookieJar, SameSite};
use chrono::{DateTime, Duration, Utc};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::FromRow;
use uuid::Uuid;

use crate::db::{normalize_bilingual_mode, DbPool};
use crate::error::{AppError, AppResult};
use crate::state::AppState;

const SESSION_COOKIE_NAME: &str = "lecto_session";
const SESSION_TTL_DAYS: i64 = 30;
const INVITE_TTL_DAYS: i64 = 7;

#[derive(Debug, Clone, FromRow)]
pub struct UserRow {
    pub id: String,
    pub username: String,
    pub display_name: String,
    pub password_hash: String,
    pub role: String,
    pub is_active: bool,
    pub reader_prefs_json: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct UserDto {
    pub id: String,
    pub username: String,
    pub display_name: String,
    pub role: String,
    pub is_active: bool,
    pub created_at: DateTime<Utc>,
}

impl From<UserRow> for UserDto {
    fn from(u: UserRow) -> Self {
        Self {
            id: u.id,
            username: u.username,
            display_name: u.display_name,
            role: u.role,
            is_active: u.is_active,
            created_at: u.created_at,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReaderPrefs {
    pub theme: String,
    pub font: String,
    pub font_size: i32,
    pub line_height: f64,
    pub layout: String,
    pub margin: String,
    pub default_bilingual_mode: String,
}

impl Default for ReaderPrefs {
    fn default() -> Self {
        Self {
            theme: "paper".into(),
            font: "serif".into(),
            font_size: 18,
            line_height: 1.78,
            layout: "single".into(),
            margin: "medium".into(),
            default_bilingual_mode: "dual".into(),
        }
    }
}

impl ReaderPrefs {
    fn normalize(&mut self) {
        self.default_bilingual_mode = normalize_bilingual_mode(&self.default_bilingual_mode);
    }
}

#[derive(Debug, Serialize)]
pub struct AuthStatusResponse {
    pub needs_setup: bool,
    pub user: Option<UserDto>,
}

#[derive(Debug, Deserialize)]
pub struct RegisterRequest {
    pub username: String,
    pub display_name: String,
    pub password: String,
}

#[derive(Debug, Deserialize)]
pub struct LoginRequest {
    pub username: String,
    pub password: String,
}

#[derive(Debug, Deserialize)]
pub struct UpdateMeRequest {
    pub display_name: Option<String>,
    pub current_password: Option<String>,
    pub new_password: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct CreateUserRequest {
    pub username: String,
    pub display_name: String,
    pub password: String,
    pub role: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateUserRequest {
    pub display_name: Option<String>,
    pub is_active: Option<bool>,
    pub reset_password: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct InviteResponse {
    pub token: String,
    pub expires_at: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
pub struct InviteCheckResponse {
    pub valid: bool,
    pub expires_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Serialize)]
pub struct OkResponse {
    pub ok: bool,
}

#[derive(Debug, Clone)]
pub struct AuthUser(pub UserRow);

#[derive(Debug, Clone)]
pub struct AdminUser(pub UserRow);

impl FromRequestParts<AppState> for AuthUser {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let jar = CookieJar::from_request_parts(parts, state)
            .await
            .map_err(|_| AppError::Unauthorized("无法读取登录凭证".into()))?;
        let raw_token = jar
            .get(SESSION_COOKIE_NAME)
            .map(|c| c.value().to_string())
            .ok_or_else(|| AppError::Unauthorized("请先登录".into()))?;
        let user = lookup_session_user(&state.db, &raw_token)
            .await?
            .ok_or_else(|| AppError::Unauthorized("登录会话已失效，请重新登录".into()))?;
        if !user.is_active {
            return Err(AppError::Forbidden("该账号已被停用".into()));
        }
        Ok(AuthUser(user))
    }
}

impl FromRequestParts<AppState> for AdminUser {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let AuthUser(user) = AuthUser::from_request_parts(parts, state).await?;
        if user.role != "admin" {
            return Err(AppError::Forbidden("仅管理员可访问此操作".into()));
        }
        Ok(AdminUser(user))
    }
}

fn hash_password(password: &str) -> AppResult<String> {
    if password.len() < 6 {
        return Err(AppError::BadRequest("密码长度至少为 6 位".into()));
    }
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| AppError::internal(format!("密码哈希失败: {e}")))
}

fn verify_password(password: &str, hash: &str) -> bool {
    PasswordHash::new(hash)
        .ok()
        .is_some_and(|parsed| Argon2::default().verify_password(password.as_bytes(), &parsed).is_ok())
}

fn generate_random_token() -> String {
    let mut buf = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut buf);
    hex::encode(buf)
}

fn hash_token(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

fn normalize_username(raw: &str) -> AppResult<String> {
    let u = raw.trim().to_ascii_lowercase();
    if !(2..=32).contains(&u.len()) {
        return Err(AppError::BadRequest("用户名长度需在 2–32 个字符之间".into()));
    }
    if !u.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-')) {
        return Err(AppError::BadRequest("用户名仅支持字母、数字、下划线与连字符".into()));
    }
    Ok(u)
}

fn require_display_name(raw: &str) -> AppResult<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::BadRequest("显示名称不能为空".into()));
    }
    Ok(trimmed.to_string())
}

async fn insert_user(
    db: &DbPool,
    raw_username: &str,
    raw_display_name: &str,
    password: &str,
    role: &str,
    conflict_msg: &str,
) -> AppResult<UserDto> {
    let username = normalize_username(raw_username)?;
    let exists: Option<i64> = sqlx::query_scalar("SELECT 1 FROM users WHERE username = ?")
        .bind(&username)
        .fetch_optional(db)
        .await?;
    if exists.is_some() {
        return Err(AppError::Conflict(conflict_msg.into()));
    }

    let display_name = require_display_name(raw_display_name)?;
    let password_hash = hash_password(password)?;
    let id = Uuid::now_v7().to_string();
    let now = Utc::now();
    let prefs_json = serde_json::to_string(&ReaderPrefs::default()).unwrap();

    sqlx::query(
        "INSERT INTO users (id, username, display_name, password_hash, role, is_active, reader_prefs_json, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, 1, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&username)
    .bind(&display_name)
    .bind(&password_hash)
    .bind(role)
    .bind(&prefs_json)
    .bind(now)
    .bind(now)
    .execute(db)
    .await?;

    Ok(UserDto { id, username, display_name, role: role.into(), is_active: true, created_at: now })
}

async fn create_session_cookie(state: &AppState, jar: CookieJar, user_id: &str) -> AppResult<CookieJar> {
    let raw_token = generate_random_token();
    let now = Utc::now();
    let expires_at = now + Duration::days(SESSION_TTL_DAYS);

    sqlx::query(
        "INSERT INTO sessions (id, user_id, token_hash, expires_at, created_at) VALUES (?, ?, ?, ?, ?)",
    )
    .bind(Uuid::now_v7().to_string())
    .bind(user_id)
    .bind(hash_token(&raw_token))
    .bind(expires_at)
    .bind(now)
    .execute(&state.db)
    .await?;

    let mut cookie = Cookie::new(SESSION_COOKIE_NAME, raw_token);
    cookie.set_path("/");
    cookie.set_http_only(true);
    cookie.set_same_site(SameSite::Lax);
    cookie.set_secure(state.config.cookie_secure);
    cookie.set_max_age(time::Duration::days(SESSION_TTL_DAYS));
    Ok(jar.add(cookie))
}

#[derive(FromRow)]
struct SessionUserRow {
    session_id: String,
    expires_at: DateTime<Utc>,
    id: String,
    username: String,
    display_name: String,
    password_hash: String,
    role: String,
    is_active: bool,
    reader_prefs_json: String,
    created_at: DateTime<Utc>,
}

async fn lookup_session_user(db: &DbPool, raw_token: &str) -> AppResult<Option<UserRow>> {
    let row: Option<SessionUserRow> = sqlx::query_as(
        "SELECT s.id AS session_id, s.expires_at,
                u.id, u.username, u.display_name, u.password_hash, u.role, u.is_active, u.reader_prefs_json, u.created_at
         FROM sessions s JOIN users u ON u.id = s.user_id
         WHERE s.token_hash = ?",
    )
    .bind(hash_token(raw_token))
    .fetch_optional(db)
    .await?;

    let Some(r) = row else { return Ok(None) };
    if r.expires_at < Utc::now() {
        let _ = sqlx::query("DELETE FROM sessions WHERE id = ?").bind(&r.session_id).execute(db).await;
        return Ok(None);
    }
    Ok(Some(UserRow {
        id: r.id,
        username: r.username,
        display_name: r.display_name,
        password_hash: r.password_hash,
        role: r.role,
        is_active: r.is_active,
        reader_prefs_json: r.reader_prefs_json,
        created_at: r.created_at,
    }))
}

#[derive(FromRow)]
struct InviteRow {
    id: String,
    used_by: Option<String>,
    expires_at: DateTime<Utc>,
}

async fn find_invite(db: &DbPool, raw_token: &str) -> AppResult<Option<InviteRow>> {
    Ok(sqlx::query_as("SELECT id, used_by, expires_at FROM invite_tokens WHERE token_hash = ?")
        .bind(hash_token(raw_token))
        .fetch_optional(db)
        .await?)
}

pub async fn auth_status(State(state): State<AppState>, jar: CookieJar) -> AppResult<Json<AuthStatusResponse>> {
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users").fetch_one(&state.db).await?;
    if count == 0 {
        return Ok(Json(AuthStatusResponse { needs_setup: true, user: None }));
    }
    let user = if let Some(cookie) = jar.get(SESSION_COOKIE_NAME) {
        lookup_session_user(&state.db, cookie.value())
            .await?
            .filter(|u| u.is_active)
            .map(UserDto::from)
    } else {
        None
    };
    Ok(Json(AuthStatusResponse { needs_setup: false, user }))
}

pub async fn auth_setup(
    State(state): State<AppState>,
    jar: CookieJar,
    Json(req): Json<RegisterRequest>,
) -> AppResult<(CookieJar, Json<UserDto>)> {
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users").fetch_one(&state.db).await?;
    if count > 0 {
        return Err(AppError::Forbidden("系统已完成初始化，禁止重复创建初始管理员".into()));
    }
    let user = insert_user(&state.db, &req.username, &req.display_name, &req.password, "admin", "该用户名已存在").await?;
    let jar = create_session_cookie(&state, jar, &user.id).await?;
    Ok((jar, Json(user)))
}

pub async fn auth_login(
    State(state): State<AppState>,
    jar: CookieJar,
    Json(req): Json<LoginRequest>,
) -> AppResult<(CookieJar, Json<UserDto>)> {
    let username = req.username.trim().to_ascii_lowercase();
    let user: UserRow = sqlx::query_as(
        "SELECT id, username, display_name, password_hash, role, is_active, reader_prefs_json, created_at
         FROM users WHERE username = ?",
    )
    .bind(username)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::Unauthorized("用户名或密码错误".into()))?;

    if !verify_password(&req.password, &user.password_hash) {
        return Err(AppError::Unauthorized("用户名或密码错误".into()));
    }
    if !user.is_active {
        return Err(AppError::Forbidden("该账号已被管理员停用".into()));
    }
    let jar = create_session_cookie(&state, jar, &user.id).await?;
    Ok((jar, Json(UserDto::from(user))))
}

pub async fn auth_logout(State(state): State<AppState>, jar: CookieJar) -> AppResult<(CookieJar, Json<OkResponse>)> {
    if let Some(cookie) = jar.get(SESSION_COOKIE_NAME) {
        let _ = sqlx::query("DELETE FROM sessions WHERE token_hash = ?")
            .bind(hash_token(cookie.value()))
            .execute(&state.db)
            .await;
    }
    let mut removal = Cookie::from(SESSION_COOKIE_NAME);
    removal.set_path("/");
    Ok((jar.remove(removal), Json(OkResponse { ok: true })))
}

pub async fn update_me(
    State(state): State<AppState>,
    AuthUser(mut user): AuthUser,
    Json(req): Json<UpdateMeRequest>,
) -> AppResult<Json<UserDto>> {
    if let Some(dn) = req.display_name {
        user.display_name = require_display_name(&dn)?;
    }
    if let Some(new_pw) = req.new_password.filter(|s| !s.is_empty()) {
        let cur = req
            .current_password
            .as_deref()
            .ok_or_else(|| AppError::BadRequest("修改密码需提供当前密码".into()))?;
        if !verify_password(cur, &user.password_hash) {
            return Err(AppError::BadRequest("当前密码不正确".into()));
        }
        user.password_hash = hash_password(&new_pw)?;
    }

    sqlx::query("UPDATE users SET display_name = ?, password_hash = ?, updated_at = ? WHERE id = ?")
        .bind(&user.display_name)
        .bind(&user.password_hash)
        .bind(Utc::now())
        .bind(&user.id)
        .execute(&state.db)
        .await?;

    Ok(Json(UserDto::from(user)))
}

pub async fn get_reader_prefs(AuthUser(user): AuthUser) -> AppResult<Json<ReaderPrefs>> {
    let mut prefs: ReaderPrefs = serde_json::from_str(&user.reader_prefs_json).unwrap_or_default();
    prefs.normalize();
    Ok(Json(prefs))
}

pub async fn update_reader_prefs(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Json(mut prefs): Json<ReaderPrefs>,
) -> AppResult<Json<ReaderPrefs>> {
    prefs.normalize();
    let json = serde_json::to_string(&prefs).map_err(|e| AppError::internal(format!("序列化偏好失败: {e}")))?;
    sqlx::query("UPDATE users SET reader_prefs_json = ?, updated_at = ? WHERE id = ?")
        .bind(&json)
        .bind(Utc::now())
        .bind(&user.id)
        .execute(&state.db)
        .await?;
    Ok(Json(prefs))
}

pub async fn list_users(State(state): State<AppState>, AdminUser(_): AdminUser) -> AppResult<Json<Vec<UserDto>>> {
    let list: Vec<UserDto> = sqlx::query_as(
        "SELECT id, username, display_name, role, is_active, created_at FROM users ORDER BY created_at ASC",
    )
    .fetch_all(&state.db)
    .await?;
    Ok(Json(list))
}

pub async fn create_user(
    State(state): State<AppState>,
    AdminUser(_): AdminUser,
    Json(req): Json<CreateUserRequest>,
) -> AppResult<Json<UserDto>> {
    let role = if req.role.as_deref() == Some("admin") { "admin" } else { "member" };
    Ok(Json(insert_user(&state.db, &req.username, &req.display_name, &req.password, role, "该用户名已存在").await?))
}

pub async fn update_user(
    State(state): State<AppState>,
    AdminUser(admin): AdminUser,
    Path(id): Path<String>,
    Json(req): Json<UpdateUserRequest>,
) -> AppResult<Json<UserDto>> {
    let mut target: UserRow = sqlx::query_as(
        "SELECT id, username, display_name, password_hash, role, is_active, reader_prefs_json, created_at
         FROM users WHERE id = ?",
    )
    .bind(&id)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::NotFound("用户不存在".into()))?;

    if target.id == admin.id && req.is_active == Some(false) {
        return Err(AppError::BadRequest("不能停用当前管理员自己".into()));
    }
    if let Some(dn) = req.display_name.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        target.display_name = dn.to_string();
    }
    if let Some(is_active) = req.is_active {
        target.is_active = is_active;
    }
    if let Some(pw) = req.reset_password.filter(|s| !s.is_empty()) {
        target.password_hash = hash_password(&pw)?;
    }

    sqlx::query("UPDATE users SET display_name = ?, is_active = ?, password_hash = ?, updated_at = ? WHERE id = ?")
        .bind(&target.display_name)
        .bind(target.is_active)
        .bind(&target.password_hash)
        .bind(Utc::now())
        .bind(&target.id)
        .execute(&state.db)
        .await?;

    if !target.is_active {
        let _ = sqlx::query("DELETE FROM sessions WHERE user_id = ?").bind(&target.id).execute(&state.db).await;
    }
    Ok(Json(UserDto::from(target)))
}

pub async fn create_invite(State(state): State<AppState>, AdminUser(admin): AdminUser) -> AppResult<Json<InviteResponse>> {
    let token = generate_random_token();
    let now = Utc::now();
    let expires_at = now + Duration::days(INVITE_TTL_DAYS);

    sqlx::query(
        "INSERT INTO invite_tokens (id, token_hash, created_by, used_by, expires_at, created_at) VALUES (?, ?, ?, NULL, ?, ?)",
    )
    .bind(Uuid::now_v7().to_string())
    .bind(hash_token(&token))
    .bind(&admin.id)
    .bind(expires_at)
    .bind(now)
    .execute(&state.db)
    .await?;

    Ok(Json(InviteResponse { token, expires_at }))
}

pub async fn check_invite(
    State(state): State<AppState>,
    Path(token): Path<String>,
) -> AppResult<Json<InviteCheckResponse>> {
    let found = find_invite(&state.db, &token).await?;
    let valid = found.as_ref().is_some_and(|inv| inv.used_by.is_none() && inv.expires_at > Utc::now());
    Ok(Json(InviteCheckResponse { valid, expires_at: valid.then(|| found.unwrap().expires_at) }))
}

pub async fn accept_invite(
    State(state): State<AppState>,
    jar: CookieJar,
    Path(token): Path<String>,
    Json(req): Json<RegisterRequest>,
) -> AppResult<(CookieJar, Json<UserDto>)> {
    let inv = find_invite(&state.db, &token)
        .await?
        .ok_or_else(|| AppError::NotFound("邀请链接无效或已过期".into()))?;
    if inv.used_by.is_some() || inv.expires_at <= Utc::now() {
        return Err(AppError::BadRequest("邀请链接已被使用或已过期".into()));
    }

    let user = insert_user(&state.db, &req.username, &req.display_name, &req.password, "member", "该用户名已被占用").await?;
    sqlx::query("UPDATE invite_tokens SET used_by = ? WHERE id = ?")
        .bind(&user.id)
        .bind(&inv.id)
        .execute(&state.db)
        .await?;

    let jar = create_session_cookie(&state, jar, &user.id).await?;
    Ok((jar, Json(user)))
}
