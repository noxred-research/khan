//! Hash-verified ACP schema snapshot and a bounded JSON Schema (draft 2020-12 subset) validator.
//!
//! The snapshot is the stable `schema-v1.25.0` research artifact. It is not an SDK pin and not an
//! approved dependency. The embedded bytes are re-hashed at load; a mismatch is a typed error and
//! no validator is produced.
//!
//! The supported keyword set is exactly what the snapshot uses (audited at load, fail closed):
//! `$ref` (only `#/$defs/<name>`), `type`, `properties`, `required`, `additionalProperties`,
//! `items`, `enum`, `const`, `anyOf`, `oneOf`, `allOf`, `not`, `minimum`, `maximum`, `minLength`,
//! `unevaluatedProperties: true`, `format` (annotation except integer width formats, which are
//! range-checked) and pure annotations (`description`, `title`, `default`, `discriminator`,
//! `$schema`, `$defs`, `x-*`).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use serde_json::Value;

use super::error::{AcpError, AcpResult, ErrorKind};
use crate::digest::sha256_hex;

/// SHA-256 of `schema.json` from release `schema-v1.25.0` (research snapshot, not an SDK pin).
pub const SCHEMA_SNAPSHOT_SHA256: &str =
    "4bcd1d2051ff7ed379bd9b234fb9b09c5ab9245478698e9fab805bd9b52a33a6";
/// SHA-256 of `meta.json` from release `schema-v1.25.0`.
pub const META_SNAPSHOT_SHA256: &str =
    "061edb6efa8fb2aa2792459a86ec7268de5fe665bba48b2ffe7939df01481f88";
pub const SCHEMA_SNAPSHOT_BYTES: &[u8] = include_bytes!("../../schemas/acp/schema-v1.25.0.json");
pub const META_SNAPSHOT_BYTES: &[u8] = include_bytes!("../../schemas/acp/meta-v1.25.0.json");
pub const SNAPSHOT_RELEASE: &str = "schema-v1.25.0";

/// TEST-PROFILE DEFAULT, pending owner approval: nesting depth bound for one validation.
pub const DEFAULT_MAX_VALIDATION_DEPTH: usize = 64;
/// TEST-PROFILE DEFAULT, pending owner approval: schema/value node visits per validation.
pub const DEFAULT_MAX_VALIDATION_STEPS: u64 = 200_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ValidationLimits {
    pub max_depth: usize,
    pub max_steps: u64,
}

impl Default for ValidationLimits {
    fn default() -> Self {
        Self {
            max_depth: DEFAULT_MAX_VALIDATION_DEPTH,
            max_steps: DEFAULT_MAX_VALIDATION_STEPS,
        }
    }
}

/// Who sent a message, which selects the schema root.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// Message sent by the agent to this client: validated against the snapshot root titled `Agent`.
    AgentToClient,
    /// Message sent by this client to the agent: validated against the root titled `Client`.
    ClientToAgent,
}

impl Direction {
    pub fn root_title(self) -> &'static str {
        match self {
            Self::AgentToClient => "Agent",
            Self::ClientToAgent => "Client",
        }
    }
}

/// Which side the snapshot says *handles* a method (`x-side`). Requests/notifications sent by the
/// agent are handled by the client and vice versa.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Handler {
    Agent,
    Client,
    Protocol,
}

impl Handler {
    fn parse(side: &str) -> Option<Self> {
        match side {
            "agent" => Some(Self::Agent),
            "client" => Some(Self::Client),
            "protocol" => Some(Self::Protocol),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Agent => "agent",
            Self::Client => "client",
            Self::Protocol => "protocol",
        }
    }
}

/// Definitions the snapshot attaches to one method through `x-side` + `x-method`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MethodDefs {
    pub request: Option<String>,
    pub response: Option<String>,
    pub notification: Option<String>,
}

const ANNOTATION_KEYWORDS: &[&str] = &[
    "description",
    "title",
    "default",
    "discriminator",
    "$schema",
    "$defs",
];
const VALIDATION_KEYWORDS: &[&str] = &[
    "$ref",
    "type",
    "properties",
    "required",
    "additionalProperties",
    "items",
    "enum",
    "const",
    "anyOf",
    "oneOf",
    "allOf",
    "not",
    "minimum",
    "maximum",
    "minLength",
    "unevaluatedProperties",
    "format",
];

fn is_annotation(keyword: &str) -> bool {
    ANNOTATION_KEYWORDS.contains(&keyword) || keyword.starts_with("x-")
}

pub struct Schema {
    root: Value,
    methods: BTreeMap<(Handler, String), MethodDefs>,
    keywords: BTreeSet<String>,
    protocol_major: u64,
    limits: ValidationLimits,
}

static SHARED: LazyLock<Result<Schema, AcpError>> =
    LazyLock::new(|| Schema::from_bytes(SCHEMA_SNAPSHOT_BYTES, META_SNAPSHOT_BYTES));

/// Compare a byte slice against its pinned SHA-256; the typed error carries both digests.
pub fn verify_pinned(label: &str, bytes: &[u8], expected: &str) -> AcpResult<()> {
    let actual = sha256_hex(bytes);
    if actual == expected {
        Ok(())
    } else {
        Err(AcpError::new(
            ErrorKind::SnapshotHashMismatch,
            format!("{label}: expected sha256 {expected}, got {actual}"),
        ))
    }
}

impl Schema {
    /// Process-wide validator built from the embedded, hash-verified snapshot.
    pub fn shared() -> AcpResult<&'static Schema> {
        SHARED.as_ref().map_err(Clone::clone)
    }

    pub fn load() -> AcpResult<Schema> {
        Self::from_bytes(SCHEMA_SNAPSHOT_BYTES, META_SNAPSHOT_BYTES)
    }

    /// Verify both byte strings against the pinned digests, parse, audit keywords, index methods.
    pub fn from_bytes(schema: &[u8], meta: &[u8]) -> AcpResult<Schema> {
        verify_pinned("schema.json", schema, SCHEMA_SNAPSHOT_SHA256)?;
        verify_pinned("meta.json", meta, META_SNAPSHOT_SHA256)?;
        let root = super::transport::parse_strict_json(schema).map_err(|e| {
            AcpError::new(
                ErrorKind::SnapshotInvalid,
                format!("schema.json: {}", e.code()),
            )
        })?;
        let meta = super::transport::parse_strict_json(meta).map_err(|e| {
            AcpError::new(
                ErrorKind::SnapshotInvalid,
                format!("meta.json: {}", e.code()),
            )
        })?;
        let protocol_major = meta
            .get("version")
            .and_then(Value::as_u64)
            .ok_or_else(|| AcpError::new(ErrorKind::SnapshotInvalid, "meta.json: no version"))?;
        let mut schema = Schema {
            root,
            methods: BTreeMap::new(),
            keywords: BTreeSet::new(),
            protocol_major,
            limits: ValidationLimits::default(),
        };
        schema.audit()?;
        schema.index_methods()?;
        for direction in [Direction::AgentToClient, Direction::ClientToAgent] {
            schema.root_branch(direction)?;
        }
        Ok(schema)
    }

    pub fn with_limits(mut self, limits: ValidationLimits) -> Self {
        self.limits = limits;
        self
    }

    pub fn protocol_major(&self) -> u64 {
        self.protocol_major
    }

    pub fn definition_names(&self) -> impl Iterator<Item = &str> {
        self.defs()
            .into_iter()
            .flat_map(|d| d.keys().map(String::as_str))
    }

    /// Every validation keyword the snapshot uses at a schema position.
    pub fn keywords_used(&self) -> &BTreeSet<String> {
        &self.keywords
    }

    pub fn method_table(&self) -> impl Iterator<Item = (Handler, &str, &MethodDefs)> {
        self.methods
            .iter()
            .map(|((side, method), defs)| (*side, method.as_str(), defs))
    }

    pub fn method_defs(&self, handler: Handler, method: &str) -> Option<&MethodDefs> {
        self.methods.get(&(handler, method.to_owned()))
    }

    fn defs(&self) -> Option<&serde_json::Map<String, Value>> {
        self.root.get("$defs").and_then(Value::as_object)
    }

    fn root_branch(&self, direction: Direction) -> AcpResult<&Value> {
        self.root
            .get("anyOf")
            .and_then(Value::as_array)
            .and_then(|branches| {
                branches.iter().find(|b| {
                    b.get("title").and_then(Value::as_str) == Some(direction.root_title())
                })
            })
            .ok_or_else(|| {
                AcpError::new(
                    ErrorKind::SnapshotInvalid,
                    format!("no root branch titled {}", direction.root_title()),
                )
            })
    }

    fn index_methods(&mut self) -> AcpResult<()> {
        let mut table: BTreeMap<(Handler, String), MethodDefs> = BTreeMap::new();
        let Some(defs) = self.defs() else {
            return Err(AcpError::new(ErrorKind::SnapshotInvalid, "no $defs"));
        };
        for (name, def) in defs {
            let (Some(side), Some(method)) = (
                def.get("x-side").and_then(Value::as_str),
                def.get("x-method").and_then(Value::as_str),
            ) else {
                continue;
            };
            let handler = Handler::parse(side).ok_or_else(|| {
                AcpError::new(ErrorKind::SnapshotInvalid, format!("{name}: x-side {side}"))
            })?;
            let entry = table.entry((handler, method.to_owned())).or_default();
            let slot = if name.ends_with("Notification") {
                &mut entry.notification
            } else if name.ends_with("Request") {
                &mut entry.request
            } else if name.ends_with("Response") {
                &mut entry.response
            } else {
                return Err(AcpError::new(
                    ErrorKind::SnapshotInvalid,
                    format!("{name}: unclassifiable method definition"),
                ));
            };
            if slot.replace(name.clone()).is_some() {
                return Err(AcpError::new(
                    ErrorKind::SnapshotInvalid,
                    format!("{name}: duplicate definition for {method}"),
                ));
            }
        }
        self.methods = table;
        Ok(())
    }

    fn audit(&mut self) -> AcpResult<()> {
        let mut keywords = BTreeSet::new();
        let defs = self
            .defs()
            .ok_or_else(|| AcpError::new(ErrorKind::SnapshotInvalid, "no $defs"))?;
        audit_node(&self.root, defs, &mut keywords, 0)?;
        for def in defs.values() {
            audit_node(def, defs, &mut keywords, 0)?;
        }
        self.keywords = keywords;
        Ok(())
    }

    /// Validate a whole JSON-RPC message against the snapshot root for its direction.
    pub fn validate_message(&self, direction: Direction, message: &Value) -> AcpResult<()> {
        let branch = self.root_branch(direction)?;
        self.run(branch, message, &format!("root {}", direction.root_title()))
    }

    /// Validate `value` against `#/$defs/<name>`.
    pub fn validate_def(&self, name: &str, value: &Value) -> AcpResult<()> {
        let def = self.def(name)?;
        self.run(def, value, name)
    }

    fn def(&self, name: &str) -> AcpResult<&Value> {
        self.defs().and_then(|d| d.get(name)).ok_or_else(|| {
            AcpError::new(
                ErrorKind::SchemaDefinitionUnknown,
                format!("no definition {name}"),
            )
        })
    }

    fn run(&self, node: &Value, value: &Value, label: &str) -> AcpResult<()> {
        let mut ctx = Ctx {
            schema: self,
            steps: 0,
            path: Vec::new(),
        };
        match ctx.eval(node, value, 0)? {
            None => Ok(()),
            Some(reason) => Err(AcpError::new(
                ErrorKind::SchemaViolation,
                format!("{label}: {reason}"),
            )),
        }
    }
}

fn audit_node(
    node: &Value,
    defs: &serde_json::Map<String, Value>,
    used: &mut BTreeSet<String>,
    depth: usize,
) -> AcpResult<()> {
    if depth > 256 {
        return Err(AcpError::new(
            ErrorKind::SnapshotInvalid,
            "schema nests too deeply",
        ));
    }
    let object = match node {
        Value::Bool(_) => return Ok(()),
        Value::Object(map) => map,
        _ => {
            return Err(AcpError::new(
                ErrorKind::SnapshotInvalid,
                "schema position is neither object nor boolean",
            ));
        }
    };
    for (keyword, body) in object {
        if is_annotation(keyword) {
            continue;
        }
        if !VALIDATION_KEYWORDS.contains(&keyword.as_str()) {
            return Err(AcpError::new(
                ErrorKind::SchemaKeywordUnsupported,
                format!("snapshot uses unsupported keyword {keyword}"),
            ));
        }
        used.insert(keyword.clone());
        match keyword.as_str() {
            "$ref" => {
                let target = body.as_str().and_then(|r| r.strip_prefix("#/$defs/"));
                if !target.is_some_and(|name| defs.contains_key(name)) {
                    return Err(AcpError::new(
                        ErrorKind::SnapshotInvalid,
                        format!("unresolvable $ref {body}"),
                    ));
                }
            }
            "properties" => {
                for sub in body.as_object().into_iter().flat_map(|m| m.values()) {
                    audit_node(sub, defs, used, depth + 1)?;
                }
            }
            "items" | "not" => audit_node(body, defs, used, depth + 1)?,
            "additionalProperties" => audit_node(body, defs, used, depth + 1)?,
            "unevaluatedProperties" => {
                if body != &Value::Bool(true) {
                    return Err(AcpError::new(
                        ErrorKind::SchemaKeywordUnsupported,
                        "only unevaluatedProperties: true is supported",
                    ));
                }
            }
            "anyOf" | "oneOf" | "allOf" => {
                for sub in body.as_array().into_iter().flatten() {
                    audit_node(sub, defs, used, depth + 1)?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

struct Ctx<'a> {
    schema: &'a Schema,
    steps: u64,
    path: Vec<String>,
}

type Verdict = AcpResult<Option<String>>;

impl Ctx<'_> {
    fn step(&mut self, depth: usize) -> AcpResult<()> {
        self.steps += 1;
        if depth > self.schema.limits.max_depth {
            return Err(AcpError::new(
                ErrorKind::ValidationBudgetExceeded,
                format!("depth bound {} exceeded", self.schema.limits.max_depth),
            ));
        }
        if self.steps > self.schema.limits.max_steps {
            return Err(AcpError::new(
                ErrorKind::ValidationBudgetExceeded,
                format!("step bound {} exceeded", self.schema.limits.max_steps),
            ));
        }
        Ok(())
    }

    fn fail(&self, reason: impl AsRef<str>) -> Verdict {
        let at = if self.path.is_empty() {
            "/".to_owned()
        } else {
            format!("/{}", self.path.join("/"))
        };
        Ok(Some(format!("{at}: {}", reason.as_ref())))
    }

    fn eval(&mut self, node: &Value, value: &Value, depth: usize) -> Verdict {
        self.step(depth)?;
        let object = match node {
            Value::Bool(true) => return Ok(None),
            Value::Bool(false) => return self.fail("schema is false"),
            Value::Object(map) => map,
            _ => {
                return Err(AcpError::new(
                    ErrorKind::SnapshotInvalid,
                    "schema position is neither object nor boolean",
                ));
            }
        };
        for (keyword, body) in object {
            if is_annotation(keyword) {
                continue;
            }
            let verdict = match keyword.as_str() {
                "$ref" => self.eval_ref(body, value, depth)?,
                "type" => self.eval_type(body, value)?,
                "enum" => match body.as_array() {
                    Some(items) if items.contains(value) => None,
                    _ => self.fail("value not in enum")?,
                },
                "const" => {
                    if body == value {
                        None
                    } else {
                        self.fail("value differs from const")?
                    }
                }
                "required" => self.eval_required(body, value)?,
                "properties" => self.eval_properties(body, value, depth)?,
                "additionalProperties" => self.eval_additional(object, body, value, depth)?,
                "items" => self.eval_items(body, value, depth)?,
                "anyOf" => self.eval_any(body, value, depth)?,
                "oneOf" => self.eval_one(body, value, depth)?,
                "allOf" => self.eval_all(body, value, depth)?,
                "not" => {
                    if self.matches(body, value, depth)? {
                        self.fail("value matches a `not` schema")?
                    } else {
                        None
                    }
                }
                "minimum" | "maximum" => self.eval_bound(keyword, body, value)?,
                "minLength" => match (value.as_str(), body.as_u64()) {
                    (Some(s), Some(min)) if (s.chars().count() as u64) < min => {
                        self.fail("string shorter than minLength")?
                    }
                    _ => None,
                },
                "format" => self.eval_format(body, value)?,
                "unevaluatedProperties" => None,
                other => {
                    return Err(AcpError::new(
                        ErrorKind::SchemaKeywordUnsupported,
                        format!("unsupported keyword {other}"),
                    ));
                }
            };
            if verdict.is_some() {
                return Ok(verdict);
            }
        }
        Ok(None)
    }

    fn matches(&mut self, node: &Value, value: &Value, depth: usize) -> AcpResult<bool> {
        let saved = std::mem::take(&mut self.path);
        let verdict = self.eval(node, value, depth + 1);
        self.path = saved;
        Ok(verdict?.is_none())
    }

    fn eval_ref(&mut self, body: &Value, value: &Value, depth: usize) -> Verdict {
        let name = body
            .as_str()
            .and_then(|r| r.strip_prefix("#/$defs/"))
            .ok_or_else(|| {
                AcpError::new(ErrorKind::SchemaKeywordUnsupported, "only #/$defs/ refs")
            })?;
        let target = self.schema.def(name)?;
        self.eval(target, value, depth + 1)
    }

    fn eval_type(&mut self, body: &Value, value: &Value) -> Verdict {
        let names: Vec<&str> = match body {
            Value::String(one) => vec![one.as_str()],
            Value::Array(many) => many.iter().filter_map(Value::as_str).collect(),
            _ => {
                return Err(AcpError::new(
                    ErrorKind::SnapshotInvalid,
                    "malformed type keyword",
                ));
            }
        };
        for name in &names {
            let ok = match *name {
                "object" => value.is_object(),
                "array" => value.is_array(),
                "string" => value.is_string(),
                "boolean" => value.is_boolean(),
                "null" => value.is_null(),
                "number" => value.is_number(),
                "integer" => is_integer(value),
                other => {
                    return Err(AcpError::new(
                        ErrorKind::SchemaKeywordUnsupported,
                        format!("unsupported type {other}"),
                    ));
                }
            };
            if ok {
                return Ok(None);
            }
        }
        self.fail(format!("expected type {}", names.join("|")))
    }

    fn eval_required(&mut self, body: &Value, value: &Value) -> Verdict {
        let Some(map) = value.as_object() else {
            return Ok(None);
        };
        for name in body
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            if !map.contains_key(name) {
                return self.fail(format!("missing required property {name}"));
            }
        }
        Ok(None)
    }

    fn eval_properties(&mut self, body: &Value, value: &Value, depth: usize) -> Verdict {
        let (Some(map), Some(props)) = (value.as_object(), body.as_object()) else {
            return Ok(None);
        };
        for (name, sub) in props {
            if let Some(child) = map.get(name) {
                self.path.push(name.clone());
                let verdict = self.eval(sub, child, depth + 1)?;
                self.path.pop();
                if verdict.is_some() {
                    return Ok(verdict);
                }
            }
        }
        Ok(None)
    }

    fn eval_additional(
        &mut self,
        siblings: &serde_json::Map<String, Value>,
        body: &Value,
        value: &Value,
        depth: usize,
    ) -> Verdict {
        let Some(map) = value.as_object() else {
            return Ok(None);
        };
        let declared = siblings.get("properties").and_then(Value::as_object);
        for (name, child) in map {
            if declared.is_some_and(|d| d.contains_key(name)) {
                continue;
            }
            self.path.push(name.clone());
            let verdict = self.eval(body, child, depth + 1)?;
            self.path.pop();
            if verdict.is_some() {
                return Ok(verdict);
            }
        }
        Ok(None)
    }

    fn eval_items(&mut self, body: &Value, value: &Value, depth: usize) -> Verdict {
        let Some(items) = value.as_array() else {
            return Ok(None);
        };
        for (index, child) in items.iter().enumerate() {
            self.path.push(index.to_string());
            let verdict = self.eval(body, child, depth + 1)?;
            self.path.pop();
            if verdict.is_some() {
                return Ok(verdict);
            }
        }
        Ok(None)
    }

    fn branches(body: &Value) -> AcpResult<&[Value]> {
        body.as_array()
            .map(Vec::as_slice)
            .ok_or_else(|| AcpError::new(ErrorKind::SnapshotInvalid, "combinator is not an array"))
    }

    fn eval_any(&mut self, body: &Value, value: &Value, depth: usize) -> Verdict {
        let mut first_reason = None;
        for branch in Self::branches(body)? {
            let saved = self.path.clone();
            let verdict = self.eval(branch, value, depth + 1)?;
            self.path = saved;
            match verdict {
                None => return Ok(None),
                Some(reason) => {
                    first_reason.get_or_insert(reason);
                }
            }
        }
        self.fail(format!(
            "no anyOf branch matched (first: {})",
            first_reason.as_deref().unwrap_or("no branches")
        ))
    }

    fn eval_one(&mut self, body: &Value, value: &Value, depth: usize) -> Verdict {
        let mut matched = 0usize;
        let mut first_reason = None;
        for branch in Self::branches(body)? {
            let saved = self.path.clone();
            let verdict = self.eval(branch, value, depth + 1)?;
            self.path = saved;
            match verdict {
                None => matched += 1,
                Some(reason) => {
                    first_reason.get_or_insert(reason);
                }
            }
        }
        match matched {
            1 => Ok(None),
            0 => self.fail(format!(
                "no oneOf branch matched (first: {})",
                first_reason.as_deref().unwrap_or("no branches")
            )),
            n => self.fail(format!("{n} oneOf branches matched")),
        }
    }

    fn eval_all(&mut self, body: &Value, value: &Value, depth: usize) -> Verdict {
        for branch in Self::branches(body)? {
            let verdict = self.eval(branch, value, depth + 1)?;
            if verdict.is_some() {
                return Ok(verdict);
            }
        }
        Ok(None)
    }

    fn eval_bound(&mut self, keyword: &str, body: &Value, value: &Value) -> Verdict {
        let (Some(actual), Some(bound)) = (value.as_f64(), body.as_f64()) else {
            return Ok(None);
        };
        let ok = if keyword == "minimum" {
            actual >= bound
        } else {
            actual <= bound
        };
        if ok {
            Ok(None)
        } else {
            self.fail(format!("number violates {keyword} {bound}"))
        }
    }

    fn eval_format(&mut self, body: &Value, value: &Value) -> Verdict {
        let Some(format) = body.as_str() else {
            return Ok(None);
        };
        let in_range = match format {
            "int32" => value.as_i64().map(|n| i32::try_from(n).is_ok()),
            "int64" => value.as_i64().map(|_| true),
            "uint16" => value.as_u64().map(|n| u16::try_from(n).is_ok()),
            "uint32" => value.as_u64().map(|n| u32::try_from(n).is_ok()),
            "uint64" => value.as_u64().map(|_| true),
            _ => return Ok(None),
        };
        match (is_integer(value), in_range) {
            (true, Some(false)) => self.fail(format!("integer outside {format} range")),
            (true, None)
                if value.as_f64().is_some_and(|f| f < 0.0) && format.starts_with("uint") =>
            {
                self.fail(format!("negative integer for {format}"))
            }
            _ => Ok(None),
        }
    }
}

fn is_integer(value: &Value) -> bool {
    match value {
        Value::Number(n) => {
            n.is_i64()
                || n.is_u64()
                || n.as_f64()
                    .is_some_and(|f| f.is_finite() && f.fract() == 0.0)
        }
        _ => false,
    }
}
