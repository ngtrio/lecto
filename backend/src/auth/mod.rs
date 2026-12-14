use argon2::password_hash::rand_core::OsRng;
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use axum::extract::{FromRequestParts, Path, State};
use axum::http::request::Parts;
use axum::Json;
use axum_extra::extract::cookie::{Cookie, CookieJar, SameSite};
use chrono::{DateTime, Duration, Utc};
use rand::RngCore;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter, QueryOrder, Set,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::entities::{invite_tokens, sessions, users};
use crate::error::{AppError, AppResult};
use crate::state::AppState;

pub const SESSION_COOKIE_NAME: &str = "lecto_session";
const SESSION_TTL_DAYS: i64 = 30;
const INVITE_TTL_DAYS: i64 = 7;

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct UserDto {
    pub id: String,
    pub username: String,
    pub display_name: String,
    pub role: String,
    pub is_active: bool,
    pub created_at: DateTime<Utc>,
}

impl From<users::Model> for UserDto {
    fn from(u: users::Model) -> Self {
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

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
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
            theme: "paper".to_string(),
            font: "serif".to_string(),
            font_size: 18,
            line_height: 1.78,
            layout: "single".to_string(),
            margin: "medium".to_string(),
            default_bilingual_mode: "dual".to_string(),
        }
    }
}

impl ReaderPrefs {
    fn normalize(&mut self) {
        self.default_bilingual_mode = match self.default_bilingual_mode.as_str() {
            "original" | "dual" | "translated" => self.default_bilingual_mode.clone(),
            "mask" => "dual".to_string(),
            _ => "original".to_string(),
        };
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct AuthStatusResponse {
    pub needs_setup: bool,
    pub user: Option<UserDto>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct SetupRequest {
    pub username: String,
    pub display_name: String,
    pub password: String,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct LoginRequest {
    pub username: String,
    pub password: String,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct UpdateMeRequest {
    pub display_name: Option<String>,
    pub current_password: Option<String>,
    pub new_password: Option<String>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct CreateUserRequest {
    pub username: String,
    pub display_name: String,
    pub password: String,
    pub role: Option<String>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct UpdateUserRequest {
    pub display_name: Option<String>,
    pub is_active: Option<bool>,
    pub reset_password: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct InviteResponse {
    pub token: String,
    pub expires_at: DateTime<Utc>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct InviteCheckResponse {
    pub valid: bool,
    pub expires_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct AcceptInviteRequest {
    pub username: String,
    pub display_name: String,
    pub password: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct OkResponse {
    pub ok: bool,
}

/// Authenticated user extracted from HttpOnly session cookie.
#[derive(Debug, Clone)]
pub struct AuthUser(pub users::Model);

/// Authenticated administrator extracted from HttpOnly session cookie.
#[derive(Debug, Clone)]
pub struct AdminUser(pub users::Model);

impl FromRequestParts<AppState> for AuthUser {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let jar = CookieJar::from_request_parts(parts, state)
            .await
            .map_err(|_| AppError::Unauthorized("无法读取登录凭证".to_string()))?;

        let raw_token = jar
            .get(SESSION_COOKIE_NAME)
            .map(|c| c.value().to_string())
            .ok_or_else(|| AppError::Unauthorized("请先登录".to_string()))?;

        let user = lookup_session_user(state, &raw_token)
            .await?
            .ok_or_else(|| AppError::Unauthorized("登录会话已失效，请重新登录".to_string()))?;

        if !user.is_active {
            return Err(AppError::Forbidden("该账号已被停用".to_string()));
        }

        Ok(AuthUser(user))
    }
}

impl FromRequestParts<AppState> for AdminUser {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let AuthUser(user) = AuthUser::from_request_parts(parts, state).await?;
        if user.role != "admin" {
            return Err(AppError::Forbidden("仅管理员可访问此操作".to_string()));
        }
        Ok(AdminUser(user))
    }
}

pub fn hash_password(password: &str) -> AppResult<String> {
    if password.len() < 6 {
        return Err(AppError::BadRequest("密码长度至少为 6 位".to_string()));
    }
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| AppError::internal(format!("密码哈希失败: {e}")))
}

pub fn verify_password(password: &str, hash: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(hash) else {
        return false;
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

fn generate_random_token() -> String {
    let mut buf = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut buf);
    hex::encode(buf)
}

fn hash_token(token: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(token.as_bytes());
    hex::encode(hasher.finalize())
}

fn normalize_username(raw: &str) -> AppResult<String> {
    let u = raw.trim().to_ascii_lowercase();
    if u.len() < 2 || u.len() > 32 {
        return Err(AppError::BadRequest("用户名长度需在 2–32 个字符之间".to_string()));
    }
    if !u.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        return Err(AppError::BadRequest("用户名仅支持字母、数字、下划线与连字符".to_string()));
    }
    Ok(u)
}

async fn create_session_cookie(
    state: &AppState,
    jar: CookieJar,
    user_id: &str,
) -> AppResult<CookieJar> {
    let raw_token = generate_random_token();
    let now = Utc::now();
    let expires_at = now + Duration::days(SESSION_TTL_DAYS);

    let session = sessions::ActiveModel {
        id: Set(Uuid::now_v7().to_string()),
        user_id: Set(user_id.to_string()),
        token_hash: Set(hash_token(&raw_token)),
        expires_at: Set(expires_at),
        created_at: Set(now),
    };
    session.insert(&state.db).await?;

    let mut cookie = Cookie::new(SESSION_COOKIE_NAME, raw_token);
    cookie.set_path("/");
    cookie.set_http_only(true);
    cookie.set_same_site(SameSite::Lax);
    cookie.set_secure(state.config.cookie_secure);
    cookie.set_max_age(time::Duration::days(SESSION_TTL_DAYS));

    Ok(jar.add(cookie))
}

async fn lookup_session_user(state: &AppState, raw_token: &str) -> AppResult<Option<users::Model>> {
    let token_hash = hash_token(raw_token);
    let Some(sess) = sessions::Entity::find()
        .filter(sessions::Column::TokenHash.eq(token_hash))
        .one(&state.db)
        .await?
    else {
        return Ok(None);
    };

    if sess.expires_at < Utc::now() {
        let _ = sessions::Entity::delete_by_id(sess.id).exec(&state.db).await;
        return Ok(None);
    }

    let user = users::Entity::find_by_id(sess.user_id)
        .one(&state.db)
        .await?;
    Ok(user)
}

#[utoipa::path(
    get,
    path = "/api/v1/auth/status",
    responses((status = 200, body = AuthStatusResponse)),
    tag = "auth"
)]
pub async fn auth_status(
    State(state): State<AppState>,
    jar: CookieJar,
) -> AppResult<Json<AuthStatusResponse>> {
    let user_count = users::Entity::find().count(&state.db).await?;
    if user_count == 0 {
        return Ok(Json(AuthStatusResponse {
            needs_setup: true,
            user: None,
        }));
    }

    let current_user = if let Some(cookie) = jar.get(SESSION_COOKIE_NAME) {
        lookup_session_user(&state, cookie.value())
            .await?
            .filter(|u| u.is_active)
            .map(UserDto::from)
    } else {
        None
    };

    Ok(Json(AuthStatusResponse {
        needs_setup: false,
        user: current_user,
    }))
}

#[utoipa::path(
    post,
    path = "/api/v1/auth/setup",
    request_body = SetupRequest,
    responses((status = 200, body = UserDto)),
    tag = "auth"
)]
pub async fn auth_setup(
    State(state): State<AppState>,
    jar: CookieJar,
    Json(req): Json<SetupRequest>,
) -> AppResult<(CookieJar, Json<UserDto>)> {
    let user_count = users::Entity::find().count(&state.db).await?;
    if user_count > 0 {
        return Err(AppError::Forbidden("系统已完成初始化，禁止重复创建初始管理员".to_string()));
    }

    let username = normalize_username(&req.username)?;
    let display_name = req.display_name.trim();
    if display_name.is_empty() {
        return Err(AppError::BadRequest("显示名称不能为空".to_string()));
    }
    let password_hash = hash_password(&req.password)?;
    let now = Utc::now();
    let user_id = Uuid::now_v7().to_string();

    let model = users::ActiveModel {
        id: Set(user_id.clone()),
        username: Set(username),
        display_name: Set(display_name.to_string()),
        password_hash: Set(password_hash),
        role: Set("admin".to_string()),
        is_active: Set(true),
        reader_prefs_json: Set(serde_json::to_value(ReaderPrefs::default()).unwrap()),
        created_at: Set(now),
        updated_at: Set(now),
    }
    .insert(&state.db)
    .await?;

    let jar = create_session_cookie(&state, jar, &user_id).await?;
    Ok((jar, Json(UserDto::from(model))))
}

#[utoipa::path(
    post,
    path = "/api/v1/auth/login",
    request_body = LoginRequest,
    responses((status = 200, body = UserDto)),
    tag = "auth"
)]
pub async fn auth_login(
    State(state): State<AppState>,
    jar: CookieJar,
    Json(req): Json<LoginRequest>,
) -> AppResult<(CookieJar, Json<UserDto>)> {
    let username = req.username.trim().to_ascii_lowercase();
    let user = users::Entity::find()
        .filter(users::Column::Username.eq(username))
        .one(&state.db)
        .await?
        .ok_or_else(|| AppError::Unauthorized("用户名或密码错误".to_string()))?;

    if !verify_password(&req.password, &user.password_hash) {
        return Err(AppError::Unauthorized("用户名或密码错误".to_string()));
    }
    if !user.is_active {
        return Err(AppError::Forbidden("该账号已被管理员停用".to_string()));
    }

    let jar = create_session_cookie(&state, jar, &user.id).await?;
    Ok((jar, Json(UserDto::from(user))))
}

#[utoipa::path(
    post,
    path = "/api/v1/auth/logout",
    responses((status = 200, body = OkResponse)),
    tag = "auth"
)]
pub async fn auth_logout(
    State(state): State<AppState>,
    jar: CookieJar,
) -> AppResult<(CookieJar, Json<OkResponse>)> {
    if let Some(cookie) = jar.get(SESSION_COOKIE_NAME) {
        let th = hash_token(cookie.value());
        let _ = sessions::Entity::delete_many()
            .filter(sessions::Column::TokenHash.eq(th))
            .exec(&state.db)
            .await;
    }
    let mut removal = Cookie::from(SESSION_COOKIE_NAME);
    removal.set_path("/");
    Ok((jar.remove(removal), Json(OkResponse { ok: true })))
}

#[utoipa::path(
    patch,
    path = "/api/v1/auth/me",
    request_body = UpdateMeRequest,
    responses((status = 200, body = UserDto)),
    tag = "auth"
)]
pub async fn update_me(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Json(req): Json<UpdateMeRequest>,
) -> AppResult<Json<UserDto>> {
    let mut active: users::ActiveModel = user.clone().into();
    if let Some(dn) = req.display_name {
        let trimmed = dn.trim();
        if trimmed.is_empty() {
            return Err(AppError::BadRequest("显示名称不能为空".to_string()));
        }
        active.display_name = Set(trimmed.to_string());
    }
    if let Some(new_pw) = req.new_password {
        if !new_pw.is_empty() {
            let cur = req
                .current_password
                .as_deref()
                .ok_or_else(|| AppError::BadRequest("修改密码需提供当前密码".to_string()))?;
            if !verify_password(cur, &user.password_hash) {
                return Err(AppError::BadRequest("当前密码不正确".to_string()));
            }
            active.password_hash = Set(hash_password(&new_pw)?);
        }
    }
    active.updated_at = Set(Utc::now());
    let updated = active.update(&state.db).await?;
    Ok(Json(UserDto::from(updated)))
}

#[utoipa::path(
    get,
    path = "/api/v1/settings/reader",
    responses((status = 200, body = ReaderPrefs)),
    tag = "settings"
)]
pub async fn get_reader_prefs(AuthUser(user): AuthUser) -> AppResult<Json<ReaderPrefs>> {
    let mut prefs: ReaderPrefs =
        serde_json::from_value(user.reader_prefs_json).unwrap_or_default();
    prefs.normalize();
    Ok(Json(prefs))
}

#[utoipa::path(
    put,
    path = "/api/v1/settings/reader",
    request_body = ReaderPrefs,
    responses((status = 200, body = ReaderPrefs)),
    tag = "settings"
)]
pub async fn update_reader_prefs(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Json(mut prefs): Json<ReaderPrefs>,
) -> AppResult<Json<ReaderPrefs>> {
    prefs.normalize();
    let mut active: users::ActiveModel = user.into();
    active.reader_prefs_json = Set(serde_json::to_value(&prefs)
        .map_err(|e| AppError::internal(format!("序列化偏好失败: {e}")))?);
    active.updated_at = Set(Utc::now());
    active.update(&state.db).await?;
    Ok(Json(prefs))
}

// ============================================================================
// Admin Users & Invites
// ============================================================================

#[utoipa::path(
    get,
    path = "/api/v1/admin/users",
    responses((status = 200, body = Vec<UserDto>)),
    tag = "admin"
)]
pub async fn list_users(
    State(state): State<AppState>,
    AdminUser(_admin): AdminUser,
) -> AppResult<Json<Vec<UserDto>>> {
    let list = users::Entity::find()
        .order_by_asc(users::Column::CreatedAt)
        .all(&state.db)
        .await?;
    Ok(Json(list.into_iter().map(UserDto::from).collect()))
}

#[utoipa::path(
    post,
    path = "/api/v1/admin/users",
    request_body = CreateUserRequest,
    responses((status = 200, body = UserDto)),
    tag = "admin"
)]
pub async fn create_user(
    State(state): State<AppState>,
    AdminUser(_admin): AdminUser,
    Json(req): Json<CreateUserRequest>,
) -> AppResult<Json<UserDto>> {
    let username = normalize_username(&req.username)?;
    let exists = users::Entity::find()
        .filter(users::Column::Username.eq(&username))
        .one(&state.db)
        .await?;
    if exists.is_some() {
        return Err(AppError::Conflict("该用户名已存在".to_string()));
    }

    let role = match req.role.as_deref() {
        Some("admin") => "admin",
        _ => "member",
    };
    let display_name = req.display_name.trim();
    if display_name.is_empty() {
        return Err(AppError::BadRequest("显示名称不能为空".to_string()));
    }

    let now = Utc::now();
    let created = users::ActiveModel {
        id: Set(Uuid::now_v7().to_string()),
        username: Set(username),
        display_name: Set(display_name.to_string()),
        password_hash: Set(hash_password(&req.password)?),
        role: Set(role.to_string()),
        is_active: Set(true),
        reader_prefs_json: Set(serde_json::to_value(ReaderPrefs::default()).unwrap()),
        created_at: Set(now),
        updated_at: Set(now),
    }
    .insert(&state.db)
    .await?;

    Ok(Json(UserDto::from(created)))
}

#[utoipa::path(
    patch,
    path = "/api/v1/admin/users/{id}",
    params(("id" = String, Path, description = "User ID")),
    request_body = UpdateUserRequest,
    responses((status = 200, body = UserDto)),
    tag = "admin"
)]
pub async fn update_user(
    State(state): State<AppState>,
    AdminUser(admin): AdminUser,
    Path(id): Path<String>,
    Json(req): Json<UpdateUserRequest>,
) -> AppResult<Json<UserDto>> {
    let target = users::Entity::find_by_id(&id)
        .one(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("用户不存在".to_string()))?;

    if target.id == admin.id && req.is_active == Some(false) {
        return Err(AppError::BadRequest("不能停用当前管理员自己".to_string()));
    }

    let mut active: users::ActiveModel = target.into();
    if let Some(dn) = req.display_name {
        let trimmed = dn.trim();
        if !trimmed.is_empty() {
            active.display_name = Set(trimmed.to_string());
        }
    }
    if let Some(is_active) = req.is_active {
        active.is_active = Set(is_active);
    }
    if let Some(pw) = req.reset_password {
        if !pw.is_empty() {
            active.password_hash = Set(hash_password(&pw)?);
        }
    }
    active.updated_at = Set(Utc::now());
    let updated = active.update(&state.db).await?;

    // If disabled, immediately revoke existing sessions
    if !updated.is_active {
        let _ = sessions::Entity::delete_many()
            .filter(sessions::Column::UserId.eq(&updated.id))
            .exec(&state.db)
            .await;
    }

    Ok(Json(UserDto::from(updated)))
}

#[utoipa::path(
    post,
    path = "/api/v1/admin/invites",
    responses((status = 200, body = InviteResponse)),
    tag = "admin"
)]
pub async fn create_invite(
    State(state): State<AppState>,
    AdminUser(admin): AdminUser,
) -> AppResult<Json<InviteResponse>> {
    let raw_token = generate_random_token();
    let now = Utc::now();
    let expires_at = now + Duration::days(INVITE_TTL_DAYS);

    invite_tokens::ActiveModel {
        id: Set(Uuid::now_v7().to_string()),
        token_hash: Set(hash_token(&raw_token)),
        created_by: Set(admin.id),
        used_by: Set(None),
        expires_at: Set(expires_at),
        created_at: Set(now),
    }
    .insert(&state.db)
    .await?;

    Ok(Json(InviteResponse {
        token: raw_token,
        expires_at,
    }))
}

#[utoipa::path(
    get,
    path = "/api/v1/invites/{token}",
    params(("token" = String, Path, description = "Invite token")),
    responses((status = 200, body = InviteCheckResponse)),
    tag = "auth"
)]
pub async fn check_invite(
    State(state): State<AppState>,
    Path(token): Path<String>,
) -> AppResult<Json<InviteCheckResponse>> {
    let found = invite_tokens::Entity::find()
        .filter(invite_tokens::Column::TokenHash.eq(hash_token(&token)))
        .one(&state.db)
        .await?;

    let valid = found
        .as_ref()
        .is_some_and(|inv| inv.used_by.is_none() && inv.expires_at > Utc::now());

    Ok(Json(InviteCheckResponse {
        valid,
        expires_at: if valid {
            found.map(|i| i.expires_at)
        } else {
            None
        },
    }))
}

#[utoipa::path(
    post,
    path = "/api/v1/invites/{token}/accept",
    params(("token" = String, Path, description = "Invite token")),
    request_body = AcceptInviteRequest,
    responses((status = 200, body = UserDto)),
    tag = "auth"
)]
pub async fn accept_invite(
    State(state): State<AppState>,
    jar: CookieJar,
    Path(token): Path<String>,
    Json(req): Json<AcceptInviteRequest>,
) -> AppResult<(CookieJar, Json<UserDto>)> {
    let inv = invite_tokens::Entity::find()
        .filter(invite_tokens::Column::TokenHash.eq(hash_token(&token)))
        .one(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("邀请链接无效或已过期".to_string()))?;

    if inv.used_by.is_some() || inv.expires_at <= Utc::now() {
        return Err(AppError::BadRequest("邀请链接已被使用或已过期".to_string()));
    }

    let username = normalize_username(&req.username)?;
    let exists = users::Entity::find()
        .filter(users::Column::Username.eq(&username))
        .one(&state.db)
        .await?;
    if exists.is_some() {
        return Err(AppError::Conflict("该用户名已被占用".to_string()));
    }

    let display_name = req.display_name.trim();
    if display_name.is_empty() {
        return Err(AppError::BadRequest("显示名称不能为空".to_string()));
    }

    let now = Utc::now();
    let user_id = Uuid::now_v7().to_string();
    let created = users::ActiveModel {
        id: Set(user_id.clone()),
        username: Set(username),
        display_name: Set(display_name.to_string()),
        password_hash: Set(hash_password(&req.password)?),
        role: Set("member".to_string()),
        is_active: Set(true),
        reader_prefs_json: Set(serde_json::to_value(ReaderPrefs::default()).unwrap()),
        created_at: Set(now),
        updated_at: Set(now),
    }
    .insert(&state.db)
    .await?;

    let mut inv_active: invite_tokens::ActiveModel = inv.into();
    inv_active.used_by = Set(Some(user_id.clone()));
    inv_active.update(&state.db).await?;

    let jar = create_session_cookie(&state, jar, &user_id).await?;
    Ok((jar, Json(UserDto::from(created))))
}
