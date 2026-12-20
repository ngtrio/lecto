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

use crate::db::DbPool;
use crate::error::{AppError, AppResult};
use crate::state::AppState;

const SESSION_COOKIE_NAME: &str = "lecto_session";
const SESSION_TTL_DAYS: i64 = 30;
const INVITE_TTL_DAYS: i64 = 7;

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct UserDto {
    pub id: String,
    pub username: String,
    pub display_name: String,
    #[serde(skip)]
    pub password_hash: String,
    pub role: String,
    pub is_active: bool,
    #[serde(skip)]
    pub reader_prefs_json: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ReaderPrefs {
    pub theme: String,
    pub font: String,
    pub font_size: i32,
    pub line_height: f64,
    pub layout: String,
    pub margin: String,
    pub default_bilingual_mode: String,
    pub veil: bool,
    pub spotlight: bool,
    pub show_inline_notes: bool,
    pub tr_scale: f64,
    pub tr_opacity: f64,
}

impl Default for ReaderPrefs {
    fn default() -> Self {
        Self {
            theme: "paper".into(),
            font: "serif".into(),
            font_size: 18,
            line_height: 1.78,
            layout: "scroll".into(),
            margin: "medium".into(),
            default_bilingual_mode: "dual".into(),
            veil: true,
            spotlight: true,
            show_inline_notes: true,
            tr_scale: 0.89,
            tr_opacity: 0.9,
        }
    }
}

impl ReaderPrefs {
    fn normalize(&mut self) {
        self.tr_scale = self.tr_scale.clamp(0.8, 1.0);
        self.tr_opacity = self.tr_opacity.clamp(0.55, 1.0);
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
}

#[derive(Debug, Serialize)]
pub struct InviteCheckResponse {
    pub valid: bool,
}

#[derive(Debug, Serialize)]
pub struct OkResponse {
    pub ok: bool,
}

#[derive(Debug, Clone)]
pub struct AuthUser(pub UserDto);

#[derive(Debug, Clone)]
pub struct AdminUser(pub UserDto);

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
    if trimmed.is_empty() { Err(AppError::BadRequest("显示名称不能为空".into())) } else { Ok(trimmed.into()) }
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
    let reader_prefs_json = serde_json::to_string(&ReaderPrefs::default()).unwrap();

    sqlx::query(
        "INSERT INTO users (id, username, display_name, password_hash, role, is_active, reader_prefs_json, created_at)
         VALUES (?, ?, ?, ?, ?, 1, ?, ?)",
    )
    .bind(&id).bind(&username).bind(&display_name).bind(&password_hash)
    .bind(role).bind(&reader_prefs_json).bind(now)
    .execute(db)
    .await?;

    Ok(UserDto { id, username, display_name, password_hash, role: role.into(), is_active: true, reader_prefs_json, created_at: now })
}

async fn create_session_cookie(state: &AppState, jar: CookieJar, user_id: &str) -> AppResult<CookieJar> {
    let raw_token = generate_random_token();
    let now = Utc::now();
    let expires_at = now + Duration::days(SESSION_TTL_DAYS);
    let _ = sqlx::query("DELETE FROM sessions WHERE expires_at <= ?").bind(now).execute(&state.db).await;

    sqlx::query("INSERT INTO sessions (token_hash, user_id, expires_at) VALUES (?, ?, ?)")
        .bind(hash_token(&raw_token)).bind(user_id).bind(expires_at)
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

async fn lookup_session_user(db: &DbPool, raw_token: &str) -> AppResult<Option<UserDto>> {
    Ok(sqlx::query_as(
        "SELECT u.id, u.username, u.display_name, u.password_hash, u.role, u.is_active, u.reader_prefs_json, u.created_at
         FROM sessions s JOIN users u ON u.id = s.user_id
         WHERE s.token_hash = ? AND s.expires_at > ?",
    )
    .bind(hash_token(raw_token))
    .bind(Utc::now())
    .fetch_optional(db)
    .await?)
}

pub async fn auth_status(State(state): State<AppState>, jar: CookieJar) -> AppResult<Json<AuthStatusResponse>> {
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users").fetch_one(&state.db).await?;
    if count == 0 {
        return Ok(Json(AuthStatusResponse { needs_setup: true, user: None }));
    }
    let user = match jar.get(SESSION_COOKIE_NAME) {
        Some(cookie) => lookup_session_user(&state.db, cookie.value()).await?.filter(|u| u.is_active),
        None => None,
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
    let user: UserDto = sqlx::query_as("SELECT * FROM users WHERE username = ?")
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
    Ok((jar, Json(user)))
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
        let cur = req.current_password.as_deref().ok_or_else(|| AppError::BadRequest("修改密码需提供当前密码".into()))?;
        if !verify_password(cur, &user.password_hash) {
            return Err(AppError::BadRequest("当前密码不正确".into()));
        }
        user.password_hash = hash_password(&new_pw)?;
    }

    sqlx::query("UPDATE users SET display_name = ?, password_hash = ? WHERE id = ?")
        .bind(&user.display_name).bind(&user.password_hash).bind(&user.id)
        .execute(&state.db)
        .await?;
    Ok(Json(user))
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
    sqlx::query("UPDATE users SET reader_prefs_json = ? WHERE id = ?")
        .bind(&json).bind(&user.id)
        .execute(&state.db)
        .await?;
    Ok(Json(prefs))
}

pub async fn list_users(State(state): State<AppState>, AdminUser(_): AdminUser) -> AppResult<Json<Vec<UserDto>>> {
    Ok(Json(sqlx::query_as("SELECT * FROM users ORDER BY created_at ASC").fetch_all(&state.db).await?))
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
    let mut target: UserDto = sqlx::query_as("SELECT * FROM users WHERE id = ?")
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

    sqlx::query("UPDATE users SET display_name = ?, is_active = ?, password_hash = ? WHERE id = ?")
        .bind(&target.display_name).bind(target.is_active).bind(&target.password_hash).bind(&target.id)
        .execute(&state.db)
        .await?;

    if !target.is_active {
        let _ = sqlx::query("DELETE FROM sessions WHERE user_id = ?").bind(&target.id).execute(&state.db).await;
    }
    Ok(Json(target))
}

pub async fn create_invite(State(state): State<AppState>, AdminUser(_): AdminUser) -> AppResult<Json<InviteResponse>> {
    let token = generate_random_token();
    let now = Utc::now();
    let _ = sqlx::query("DELETE FROM invites WHERE expires_at <= ?").bind(now).execute(&state.db).await;
    sqlx::query("INSERT INTO invites (token_hash, expires_at) VALUES (?, ?)")
        .bind(hash_token(&token)).bind(now + Duration::days(INVITE_TTL_DAYS))
        .execute(&state.db)
        .await?;
    Ok(Json(InviteResponse { token }))
}

pub async fn check_invite(State(state): State<AppState>, Path(token): Path<String>) -> AppResult<Json<InviteCheckResponse>> {
    let valid: Option<i64> = sqlx::query_scalar("SELECT 1 FROM invites WHERE token_hash = ? AND expires_at > ?")
        .bind(hash_token(&token)).bind(Utc::now())
        .fetch_optional(&state.db)
        .await?;
    Ok(Json(InviteCheckResponse { valid: valid.is_some() }))
}

pub async fn accept_invite(
    State(state): State<AppState>,
    jar: CookieJar,
    Path(token): Path<String>,
    Json(req): Json<RegisterRequest>,
) -> AppResult<(CookieJar, Json<UserDto>)> {
    let token_hash = hash_token(&token);
    let now = Utc::now();
    let exp: Option<DateTime<Utc>> = sqlx::query_scalar("SELECT expires_at FROM invites WHERE token_hash = ?")
        .bind(&token_hash)
        .fetch_optional(&state.db)
        .await?;
    match exp {
        None => return Err(AppError::NotFound("邀请链接无效或已过期".into())),
        Some(e) if e <= now => {
            let _ = sqlx::query("DELETE FROM invites WHERE token_hash = ?").bind(&token_hash).execute(&state.db).await;
            return Err(AppError::BadRequest("邀请链接已被使用或已过期".into()));
        }
        Some(_) => {}
    }

    let user = insert_user(&state.db, &req.username, &req.display_name, &req.password, "member", "该用户名已被占用").await?;
    let _ = sqlx::query("DELETE FROM invites WHERE token_hash = ?").bind(&token_hash).execute(&state.db).await;
    let jar = create_session_cookie(&state, jar, &user.id).await?;
    Ok((jar, Json(user)))
}

#[cfg(test)]
mod tests {
    use super::ReaderPrefs;

    #[test]
    fn partial_reader_prefs_json_fills_defaults() {
        let json = r#"{"theme":"paper","font":"serif","font_size":18,"line_height":1.78,"layout":"scroll","margin":"narrow","default_bilingual_mode":"dual"}"#;
        let prefs: ReaderPrefs = serde_json::from_str(json).unwrap();
        assert_eq!(prefs, ReaderPrefs { margin: "narrow".into(), ..ReaderPrefs::default() });
    }
}
