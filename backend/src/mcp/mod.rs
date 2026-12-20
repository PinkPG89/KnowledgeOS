//! `KnowledgeOS` 내장 MCP(Model Context Protocol) 서버 모듈입니다.
//!
//! Streamable HTTP(`POST /mcp`, Bearer 토큰 기반 계정·폴더 권한 적용)와
//! 로컬 `stdio`(`knowledgeos-backend mcp-stdio`) 두 전송 경로가
//! 동일한 JSON-RPC 디스패처와 Vault 권한·도구 계층을 공유합니다.

pub mod handler;
pub mod http;
pub mod protocol;
pub mod stdio;
pub mod tools;
