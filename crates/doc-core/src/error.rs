use std::fmt;
use thiserror::Error;

/// 单个文档校验问题，携带精确的 JSON 路径与可读说明。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationIssue {
    pub path: String,
    pub message: String,
}

impl ValidationIssue {
    pub fn new(path: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            message: message.into(),
        }
    }
}

impl fmt::Display for ValidationIssue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.path, self.message)
    }
}

/// 核心引擎统一错误类型。
#[derive(Debug, Error)]
pub enum DocError {
    #[error("文档结构校验失败（共 {count} 项）", count = .0.len())]
    Validation(Vec<ValidationIssue>),

    #[error("I/O 错误: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON 序列化/反序列化失败: {0}")]
    Json(#[from] serde_json::Error),

    #[error("渲染失败: {0}")]
    Render(String),

    #[error("版本冲突：期望 rev={expected_rev}，当前 rev={current_rev}")]
    Conflict { expected_rev: u64, current_rev: u64 },

    #[error("未找到目标资源: {0}")]
    NotFound(String),
}

impl DocError {
    pub fn validation(issues: Vec<ValidationIssue>) -> Self {
        Self::Validation(issues)
    }
}
