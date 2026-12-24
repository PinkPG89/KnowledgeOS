BEGIN;

CREATE SCHEMA IF NOT EXISTS knowledgeos_auth;

-- 0. Legacy public.knowledgeos_web_accounts 테이블이 존재하면 knowledgeos_auth로 이전
DO $$
BEGIN
    IF to_regclass('public.knowledgeos_web_accounts') IS NOT NULL THEN
        IF to_regclass('knowledgeos_auth.knowledgeos_web_accounts') IS NOT NULL THEN
            RAISE EXCEPTION 'KnowledgeOS account tables exist in both schemas';
        END IF;
        ALTER TABLE public.knowledgeos_web_accounts SET SCHEMA knowledgeos_auth;
    END IF;
END;
$$;

-- 1. 사용자 계정 테이블 (Tailscale 폐쇄망 호스팅 계정 v2)
CREATE TABLE IF NOT EXISTS knowledgeos_auth.users (
    id TEXT PRIMARY KEY CHECK (id ~ '^[A-Za-z0-9_-]{1,64}$'),
    display_name TEXT NOT NULL DEFAULT '',
    platform_role TEXT NOT NULL DEFAULT 'user' CHECK (platform_role IN ('user', 'ops_admin')),
    status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('pending_approval', 'active', 'disabled')),
    vault_id TEXT NOT NULL DEFAULT 'default',
    doc_role TEXT NOT NULL DEFAULT 'reader' CHECK (doc_role IN ('reader', 'editor')),
    scope_root TEXT NOT NULL DEFAULT '',
    password_hash TEXT NOT NULL CHECK (password_hash LIKE '$argon2id$%'),
    kdf_version SMALLINT NOT NULL DEFAULT 1 CHECK (kdf_version >= 1),
    storage_quota_bytes BIGINT CHECK (storage_quota_bytes IS NULL OR storage_quota_bytes > 0),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    disabled_at TIMESTAMPTZ
);

ALTER TABLE knowledgeos_auth.users
    ADD COLUMN IF NOT EXISTS kdf_version SMALLINT NOT NULL DEFAULT 1;

-- 기존 knowledgeos_web_accounts 데이터가 있으면 users로 무손실 이관
DO $$
BEGIN
    IF to_regclass('knowledgeos_auth.knowledgeos_web_accounts') IS NOT NULL THEN
        INSERT INTO knowledgeos_auth.users (id, platform_role, status, doc_role, scope_root, password_hash)
        SELECT id, 'user', 'active', role, scope_root, password_hash
        FROM knowledgeos_auth.knowledgeos_web_accounts
        ON CONFLICT (id) DO NOTHING;
    END IF;
END;
$$;

-- 2. 관리자 초대 토큰 테이블 (원문 미저장, 도메인 분리 SHA-256만 저장)
CREATE TABLE IF NOT EXISTS knowledgeos_auth.invitations (
    invite_id TEXT PRIMARY KEY,
    token_sha256 BYTEA NOT NULL UNIQUE CHECK (octet_length(token_sha256) = 32),
    suggested_user_id TEXT CHECK (suggested_user_id IS NULL OR suggested_user_id ~ '^[A-Za-z0-9_-]{1,64}$'),
    display_name TEXT NOT NULL DEFAULT '',
    doc_role TEXT NOT NULL CHECK (doc_role IN ('reader', 'editor')),
    scope_root TEXT NOT NULL,
    auto_create_user_folder BOOLEAN NOT NULL DEFAULT FALSE,
    storage_quota_bytes BIGINT CHECK (storage_quota_bytes IS NULL OR storage_quota_bytes > 0),
    created_by TEXT NOT NULL REFERENCES knowledgeos_auth.users(id),
    expires_at TIMESTAMPTZ NOT NULL,
    consumed_by TEXT REFERENCES knowledgeos_auth.users(id),
    consumed_at TIMESTAMPTZ,
    revoked_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

ALTER TABLE knowledgeos_auth.invitations
    ADD COLUMN IF NOT EXISTS display_name TEXT NOT NULL DEFAULT '';

-- 3. 영속 웹 세션 테이블 (재시작 유지 및 계정 비활성화 시 즉시 강제 만료)
CREATE TABLE IF NOT EXISTS knowledgeos_auth.web_sessions (
    session_id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL REFERENCES knowledgeos_auth.users(id) ON DELETE CASCADE,
    token_sha256 BYTEA NOT NULL UNIQUE CHECK (octet_length(token_sha256) = 32),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    last_seen_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    expires_at TIMESTAMPTZ NOT NULL,
    revoked_at TIMESTAMPTZ
);

CREATE INDEX IF NOT EXISTS idx_web_sessions_user_active
    ON knowledgeos_auth.web_sessions (user_id) WHERE revoked_at IS NULL;

-- 4. 호스팅 MCP / API 전용 Scoped 토큰 테이블
CREATE TABLE IF NOT EXISTS knowledgeos_auth.api_tokens (
    token_id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL REFERENCES knowledgeos_auth.users(id) ON DELETE CASCADE,
    label TEXT NOT NULL,
    token_sha256 BYTEA NOT NULL UNIQUE CHECK (octet_length(token_sha256) = 32),
    doc_role TEXT NOT NULL CHECK (doc_role IN ('reader', 'editor')),
    scope_root TEXT NOT NULL,
    expires_at TIMESTAMPTZ,
    last_used_at TIMESTAMPTZ,
    revoked_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_api_tokens_user_active
    ON knowledgeos_auth.api_tokens (user_id) WHERE revoked_at IS NULL;

-- 5. 불변 계정·권한 감사 로그 (Append-only)
CREATE TABLE IF NOT EXISTS knowledgeos_auth.audit_events (
    seq BIGSERIAL PRIMARY KEY,
    actor_user_id TEXT,
    target_user_id TEXT,
    action TEXT NOT NULL,
    details_json JSONB NOT NULL DEFAULT '{}'::jsonb,
    occurred_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_audit_events_occurred_at
    ON knowledgeos_auth.audit_events (occurred_at DESC, seq DESC);

COMMIT;
