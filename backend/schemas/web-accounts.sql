BEGIN;

CREATE SCHEMA IF NOT EXISTS knowledgeos_auth;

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

CREATE TABLE IF NOT EXISTS knowledgeos_auth.knowledgeos_web_accounts (
    id text PRIMARY KEY,
    role text NOT NULL CHECK (role IN ('reader', 'editor')),
    scope_root text NOT NULL,
    password_hash text NOT NULL CHECK (password_hash LIKE '$argon2id$%')
);

COMMIT;
