//! 設定ファイル `config.json` (リソース一覧、リソースごとの最後の位置、各種オプション) の読み書き。
//!
//! 形式は xviewer の `config.json` と同じ (ファイルを写せば使える)。`window_position` だけは rviewer で足した。
//! 場所は `osdep::config_dir` / `cache_dir` / `data_dir` (`RVIEWER_DIR` で上書きできる)。
//!
//! 読み込みは寛容にする。壊れた JSON は警告して既定値、型が違う項目は既定値、
//! 不正なリソースは飛ばす。

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;

use crate::appearance::normalize_appearance;
use crate::osdep::{self, Env, Os};
use crate::placement::WindowPosition;

/// Markdown 内の HTML の扱い: text (文字として表示) / safe (CSP で守って描画) / raw (そのまま描画)。
pub const MARKDOWN_HTML_MODES: [&str; 3] = ["text", "safe", "raw"];
pub const DEFAULT_MARKDOWN_HTML: &str = "safe";

/// テキストを開くコマンドの既定 (`memo_command` が無いか空のとき)。
pub const DEFAULT_MEMO_COMMAND: &str = "xmemo";

/// 正しい値の文字列はそのまま、それ以外 (無い、bool、数値、不明な文字列) は `"safe"` にする。
pub fn normalize_markdown_html(value: Option<&Value>) -> &'static str {
    match value.and_then(Value::as_str) {
        Some(s) => MARKDOWN_HTML_MODES
            .iter()
            .copied()
            .find(|m| *m == s)
            .unwrap_or(DEFAULT_MARKDOWN_HTML),
        None => DEFAULT_MARKDOWN_HTML,
    }
}

/// `geometry` を大きさ `WxH` だけにする。xviewer の `WxH+X+Y` / `WxH-X+Y` は位置を捨てる。
/// 形が `WxH` (数字 x 数字) でなければ空文字 (= 保存した大きさ無し)。
pub fn normalize_geometry(value: &str) -> String {
    let size = value.split(['+', '-']).next().unwrap_or("");
    match size.split_once('x') {
        Some((w, h))
            if !w.is_empty()
                && !h.is_empty()
                && w.bytes().all(|b| b.is_ascii_digit())
                && h.bytes().all(|b| b.is_ascii_digit()) =>
        {
            size.to_owned()
        }
        _ => String::new(),
    }
}

/// リソースの種類。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResourceType {
    Local,
    Ssh,
    Git,
    Mcp,
}

impl ResourceType {
    pub fn as_str(self) -> &'static str {
        match self {
            ResourceType::Local => "local",
            ResourceType::Ssh => "ssh",
            ResourceType::Git => "git",
            ResourceType::Mcp => "mcp",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "local" => Some(ResourceType::Local),
            "ssh" => Some(ResourceType::Ssh),
            "git" => Some(ResourceType::Git),
            "mcp" => Some(ResourceType::Mcp),
            _ => None,
        }
    }
}

impl Serialize for ResourceType {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

/// MCP のリソースの待ち受ける場所。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum McpPlace {
    /// このコンピューター。
    #[default]
    Local,
    /// SSH の接続先 (リモート ポート転送で受ける)。
    Ssh,
}

impl McpPlace {
    pub fn as_str(self) -> &'static str {
        match self {
            McpPlace::Local => "local",
            McpPlace::Ssh => "ssh",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "local" => Some(McpPlace::Local),
            "ssh" => Some(McpPlace::Ssh),
            _ => None,
        }
    }
}

impl Serialize for McpPlace {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

/// 参照対象 1 件。種類により使う項目が異なる。
///
/// - local: `path` (ローカルのディレクトリ)
/// - ssh: `host` (user@host や ~/.ssh/config の別名)、`port` (空なら既定)、`path` (リモートのディレクトリ)
/// - git: `url` (https / ssh の URL)
/// - mcp: `mcp_place` (local / ssh)、`path` (開いてよいフォルダ)。ssh なら `host` と `port` (SSH のポート)。
///   待ち受けるポートとトークンは持たない (`rv.json` にある)。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Resource {
    #[serde(rename = "type")]
    pub kind: ResourceType,
    pub name: String,
    pub path: String,
    pub host: String,
    pub port: String,
    pub url: String,
    /// MCP のリソースだけが持つ (ほかの種類は `None` で、JSON に書かない)。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mcp_place: Option<McpPlace>,
    pub id: String,
}

fn new_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

/// Python の `str()` 相当 (スカラーだけ。null は呼び出し側で除く)。
fn py_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Bool(true) => "True".to_owned(),
        Value::Bool(false) => "False".to_owned(),
        other => other.to_string(),
    }
}

/// Python の真偽値の判定相当。
fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// `v or default` の文字列版 (偽なら `default`、それ以外は `str(v)`)。
fn str_or(v: Option<&Value>, default: &str) -> String {
    match v {
        Some(v) if truthy(v) => py_str(v),
        _ => default.to_owned(),
    }
}

impl Resource {
    /// 種類だけを決めた空のリソース (id は新しく振る)。
    pub fn new(kind: ResourceType) -> Self {
        Resource {
            kind,
            name: String::new(),
            path: String::new(),
            host: String::new(),
            port: String::new(),
            url: String::new(),
            mcp_place: None,
            id: new_id(),
        }
    }

    /// 一覧に出す名前。`name` があればそれ、無ければ種類ごとの既定。
    pub fn display_name(&self) -> String {
        if !self.name.is_empty() {
            return self.name.clone();
        }
        match self.kind {
            ResourceType::Local => self.path.clone(),
            ResourceType::Ssh => {
                let p = if self.path.is_empty() {
                    "~"
                } else {
                    &self.path
                };
                format!("{}:{}", self.host, p)
            }
            ResourceType::Git => self.url.clone(),
            ResourceType::Mcp => match self.mcp_place {
                Some(McpPlace::Ssh) => format!("MCP ({})", self.host),
                _ => "MCP (ローカル)".to_owned(),
            },
        }
    }

    /// JSON の値から作る。`id` が無ければ uuid4 の hex。不明な種類やオブジェクトでない値は `Err`。
    pub fn from_value(v: &Value) -> Result<Resource, String> {
        let obj = v
            .as_object()
            .ok_or_else(|| format!("リソース定義がオブジェクトではありません: {v}"))?;
        let get = |k: &str| obj.get(k).filter(|x| !x.is_null()).map(py_str);
        let kind = match get("type") {
            Some(t) => {
                ResourceType::parse(&t).ok_or_else(|| format!("不明なリソース種別: '{t}'"))?
            }
            None => return Err("不明なリソース種別: None".to_owned()),
        };
        let mcp_place = if kind == ResourceType::Mcp {
            let p = get("mcp_place");
            match p.as_deref().and_then(McpPlace::parse) {
                Some(p) => Some(p),
                None => {
                    return Err(match p {
                        Some(p) => format!("不明な MCP の待ち受ける場所: '{p}'"),
                        None => "不明な MCP の待ち受ける場所: None".to_owned(),
                    });
                }
            }
        } else {
            None
        };
        Ok(Resource {
            kind,
            name: get("name").unwrap_or_default(),
            path: get("path").unwrap_or_default(),
            host: get("host").unwrap_or_default(),
            port: get("port").unwrap_or_default(),
            url: get("url").unwrap_or_default(),
            mcp_place,
            id: get("id").unwrap_or_else(new_id),
        })
    }
}

/// リソースごとに記憶する最後の位置。`path` はリソースのルートからの相対パス (`/` 区切り、ルートは `""`)。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Location {
    pub path: String,
    pub branch: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub path: PathBuf,
    pub resources: Vec<Resource>,
    pub locations: BTreeMap<String, Location>,
    pub show_hidden: bool,
    /// Markdown を開くとき行番号を付けるか。
    pub markdown_line_numbers: bool,
    /// Markdown 内の HTML の扱い: text / safe / raw。
    pub markdown_html: String,
    /// テキストファイルを渡すコマンド。`{file}` があればそこへ、無ければ末尾にファイルを付ける。
    pub memo_command: String,
    /// ウィンドウの大きさ `WxH` (空は保存なし)。位置は `window_position`。
    pub geometry: String,
    /// ウィンドウの位置と、そのときのディスプレイの構成 (`None` は保存なし)。
    pub window_position: Option<WindowPosition>,
    pub sash: i64,
    /// 外観: system (OS に合わせる) / light / dark。
    pub appearance: String,
}

#[derive(Serialize)]
struct Out<'a> {
    resources: &'a [Resource],
    locations: BTreeMap<&'a String, &'a Location>,
    show_hidden: bool,
    markdown_line_numbers: bool,
    markdown_html: &'a str,
    memo_command: &'a str,
    geometry: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    window_position: Option<&'a WindowPosition>,
    sash: i64,
    appearance: &'a str,
}

impl Config {
    /// 既定値の設定 (読み書きする場所は `path`)。
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Config {
            path: path.into(),
            resources: Vec::new(),
            locations: BTreeMap::new(),
            show_hidden: false,
            markdown_line_numbers: true,
            markdown_html: DEFAULT_MARKDOWN_HTML.to_owned(),
            memo_command: DEFAULT_MEMO_COMMAND.to_owned(),
            geometry: String::new(),
            window_position: None,
            sash: 0,
            appearance: "system".to_owned(),
        }
    }

    /// 指定の OS と環境での、既定の場所 (`<config_dir>/config.json`) の設定。
    pub fn at(os: Os, env: &Env) -> Self {
        Config::new(osdep::config_dir(os, env).join("config.json"))
    }

    /// 実環境の既定の場所の設定。
    pub fn here() -> Self {
        Config::new(osdep::config_dir_here().join("config.json"))
    }

    // ---- 読み書き ----

    /// ファイルを読む。無ければ既定値。読めない・壊れているときは警告を標準エラーに出して既定値。
    pub fn load(mut self) -> Self {
        match fs::read_to_string(&self.path) {
            Ok(text) => {
                for w in self.apply_json(&text) {
                    eprintln!("rviewer: {w}");
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => eprintln!(
                "rviewer: 設定ファイルを読めません ({}): {e}",
                self.path.display()
            ),
        }
        self
    }

    /// JSON の文章を読み込んで反映する。警告 (壊れた JSON、無視したリソース) を返す。
    pub fn apply_json(&mut self, text: &str) -> Vec<String> {
        let mut warns = Vec::new();
        let data: Value = match serde_json::from_str(text) {
            Ok(v) => v,
            Err(e) => {
                warns.push(format!(
                    "設定ファイルを読めません ({}): {e}",
                    self.path.display()
                ));
                return warns;
            }
        };
        let Some(data) = data.as_object() else {
            warns.push(format!(
                "設定ファイルを読めません ({}): 最上位がオブジェクトではありません",
                self.path.display()
            ));
            return warns;
        };
        if let Some(list) = data.get("resources").and_then(Value::as_array) {
            for d in list {
                match Resource::from_value(d) {
                    Ok(r) => self.resources.push(r),
                    Err(e) => warns.push(format!("リソース定義を無視します: {e}")),
                }
            }
        }
        if let Some(locs) = data.get("locations").and_then(Value::as_object) {
            for (rid, loc) in locs {
                if let Some(loc) = loc.as_object() {
                    let s = |k: &str| match loc.get(k) {
                        Some(Value::Null) | None => String::new(),
                        Some(v) => py_str(v),
                    };
                    self.locations.insert(
                        rid.clone(),
                        Location {
                            path: s("path"),
                            branch: s("branch"),
                        },
                    );
                }
            }
        }
        self.show_hidden = data.get("show_hidden").is_some_and(truthy);
        self.markdown_line_numbers = data
            .get("markdown_line_numbers")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        self.markdown_html = normalize_markdown_html(data.get("markdown_html")).to_owned();
        self.memo_command = str_or(data.get("memo_command"), DEFAULT_MEMO_COMMAND);
        self.geometry = normalize_geometry(&str_or(data.get("geometry"), ""));
        self.window_position = data
            .get("window_position")
            .and_then(WindowPosition::from_value);
        self.appearance =
            normalize_appearance(data.get("appearance").and_then(Value::as_str)).to_owned();
        self.sash = match data.get("sash") {
            Some(Value::Number(n)) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
            Some(Value::String(s)) => s.trim().parse().ok(),
            Some(Value::Bool(b)) => Some(i64::from(*b)),
            _ => None,
        }
        .unwrap_or(0);
        warns
    }

    /// JSON の文章 (indent 2、非 ASCII はそのまま、末尾に改行)。
    /// `locations` は存在するリソースのものだけ。
    pub fn to_json(&self) -> String {
        let ids: std::collections::HashSet<&str> =
            self.resources.iter().map(|r| r.id.as_str()).collect();
        let out = Out {
            resources: &self.resources,
            locations: self
                .locations
                .iter()
                .filter(|(k, _)| ids.contains(k.as_str()))
                .collect(),
            show_hidden: self.show_hidden,
            markdown_line_numbers: self.markdown_line_numbers,
            markdown_html: &self.markdown_html,
            memo_command: &self.memo_command,
            geometry: normalize_geometry(&self.geometry),
            window_position: self.window_position.as_ref(),
            sash: self.sash,
            appearance: &self.appearance,
        };
        let mut s = serde_json::to_string_pretty(&out).expect("設定は JSON にできる");
        s.push('\n');
        s
    }

    /// 保存する。同じディレクトリの一時ファイルに書いてから置き換える (書きかけで壊れない)。
    pub fn save(&self) -> io::Result<()> {
        let dir = match self.path.parent() {
            Some(p) if !p.as_os_str().is_empty() => p,
            _ => Path::new("."),
        };
        fs::create_dir_all(dir)?;
        let mut tmp = tempfile::Builder::new()
            .prefix(".config-")
            .suffix(".json")
            .tempfile_in(dir)?;
        tmp.write_all(self.to_json().as_bytes())?;
        tmp.flush()?;
        // 一時ファイルは、ここまでの失敗では NamedTempFile の drop で、置き換えの失敗では replace_file が消す
        osdep::replace_file(tmp, &self.path)
    }

    // ---- リソース操作 ----

    pub fn get(&self, rid: &str) -> Option<&Resource> {
        self.resources.iter().find(|r| r.id == rid)
    }

    pub fn add(&mut self, res: Resource) {
        self.resources.push(res);
    }

    /// 同じ id のリソースを置き換える。無ければ末尾に足す。
    pub fn replace(&mut self, res: Resource) {
        match self.resources.iter_mut().find(|r| r.id == res.id) {
            Some(slot) => *slot = res,
            None => self.resources.push(res),
        }
    }

    /// リソースと、その最後の位置を消す。
    pub fn remove(&mut self, rid: &str) {
        self.resources.retain(|r| r.id != rid);
        self.locations.remove(rid);
    }

    /// リソースを `delta` だけ動かす (範囲に収める)。
    pub fn move_resource(&mut self, rid: &str, delta: isize) {
        let Some(idx) = self.resources.iter().position(|r| r.id == rid) else {
            return;
        };
        let last = self.resources.len() as isize - 1;
        let j = (idx as isize + delta).clamp(0, last) as usize;
        let r = self.resources.remove(idx);
        self.resources.insert(j, r);
    }

    /// リソースの最後の位置 (無ければ空で作る)。
    pub fn location(&mut self, rid: &str) -> &mut Location {
        self.locations.entry(rid.to_owned()).or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::placement::Display;
    use serde_json::json;

    const WIN: Os = Os::Windows;
    const LIN: Os = Os::Linux;

    /// xviewer の conftest の isolated_dirs 相当。RVIEWER_DIR を一時ディレクトリへ向けた環境。
    struct Iso {
        _t: tempfile::TempDir,
        dir: PathBuf,
        env: Env,
    }

    fn isolated() -> Iso {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("rvdir");
        let env = Env::new(t.path()).with("RVIEWER_DIR", dir.to_str().unwrap());
        Iso { _t: t, dir, env }
    }

    fn write_config(iso: &Iso, text: &str) {
        fs::create_dir_all(&iso.dir).unwrap();
        fs::write(iso.dir.join("config.json"), text).unwrap();
    }

    fn local(path: &str) -> Resource {
        let mut r = Resource::new(ResourceType::Local);
        r.path = path.to_owned();
        r
    }

    #[test]
    fn test_dir_from_env() {
        let iso = isolated();
        assert_eq!(osdep::config_dir(LIN, &iso.env), iso.dir);
        assert_eq!(osdep::config_dir(WIN, &iso.env), iso.dir);
        assert_eq!(Config::at(LIN, &iso.env).path, iso.dir.join("config.json"));
    }

    #[test]
    fn test_roundtrip() {
        let iso = isolated();
        let mut cfg = Config::at(LIN, &iso.env);
        let mut a = local("/tmp");
        a.name = "home".into();
        let mut b = Resource::new(ResourceType::Ssh);
        b.host = "user@example".into();
        b.port = "2222".into();
        b.path = "~/work".into();
        let mut g = Resource::new(ResourceType::Git);
        g.url = "https://github.com/owner/repo.git".into();
        for r in [&a, &b, &g] {
            cfg.add(r.clone());
        }
        cfg.location(&a.id).path = "x/y".into();
        cfg.location(&g.id).branch = "main".into();
        cfg.show_hidden = true;
        cfg.memo_command = "memo --new {file}".into();
        cfg.appearance = "dark".into();
        cfg.markdown_line_numbers = false;
        cfg.markdown_html = "raw".into();
        cfg.save().unwrap();

        let cfg2 = Config::at(LIN, &iso.env).load();
        let ids: Vec<_> = cfg2.resources.iter().map(|r| r.id.clone()).collect();
        assert_eq!(ids, [a.id.clone(), b.id.clone(), g.id.clone()]);
        assert_eq!(cfg2.get(&b.id).unwrap().port, "2222");
        assert_eq!(cfg2.locations[&a.id].path, "x/y");
        assert_eq!(cfg2.locations[&g.id].branch, "main");
        assert!(cfg2.show_hidden);
        assert_eq!(cfg2.memo_command, "memo --new {file}");
        assert_eq!(cfg2.appearance, "dark");
        assert!(!cfg2.markdown_line_numbers);
        assert_eq!(cfg2.markdown_html, "raw");
    }

    fn mcp(place: McpPlace, path: &str) -> Resource {
        let mut r = Resource::new(ResourceType::Mcp);
        r.mcp_place = Some(place);
        r.path = path.to_owned();
        r
    }

    #[test]
    fn mcp_resources_round_trip() {
        let iso = isolated();
        let mut cfg = Config::at(LIN, &iso.env);
        let a = mcp(McpPlace::Local, "~");
        let mut b = mcp(McpPlace::Ssh, "~/work");
        b.host = "user@example".into();
        b.port = "2222".into();
        cfg.add(a.clone());
        cfg.add(b.clone());
        cfg.save().unwrap();

        let cfg2 = Config::at(LIN, &iso.env).load();
        assert_eq!(cfg2.resources, [a, b]);
        let v: Value = serde_json::from_str(&cfg2.to_json()).unwrap();
        assert_eq!(v["resources"][0]["type"], "mcp");
        assert_eq!(v["resources"][0]["mcp_place"], "local");
        assert_eq!(v["resources"][1]["mcp_place"], "ssh");
    }

    #[test]
    fn json_without_mcp_is_unchanged() {
        let mut cfg = Config::new("config.json");
        let mut r = local("/tmp");
        r.id = "a".into();
        cfg.add(r);
        let expected = r#"{
  "resources": [
    {
      "type": "local",
      "name": "",
      "path": "/tmp",
      "host": "",
      "port": "",
      "url": "",
      "id": "a"
    }
  ],
  "locations": {},
  "show_hidden": false,
  "markdown_line_numbers": true,
  "markdown_html": "safe",
  "memo_command": "xmemo",
  "geometry": "",
  "sash": 0,
  "appearance": "system"
}
"#;
        assert_eq!(cfg.to_json(), expected);
        // MCP 以外に書かれた mcp_place は読まない (書き戻さない)
        let mut read = Config::new("config.json");
        let warns = read.apply_json(
            &expected.replace("\"url\": \"\",", "\"url\": \"\", \"mcp_place\": \"ssh\","),
        );
        assert!(warns.is_empty(), "{warns:?}");
        assert_eq!(read.to_json(), expected);
    }

    #[test]
    fn mcp_with_unknown_place_is_skipped() {
        let mut cfg = Config::new("config.json");
        let warns = cfg.apply_json(
            r#"{"resources": [
                {"type": "mcp", "mcp_place": "cloud", "path": "~", "id": "a"},
                {"type": "mcp", "path": "~", "id": "b"},
                {"type": "mcp", "mcp_place": 1, "path": "~", "id": "c"},
                {"type": "mcp", "mcp_place": "local", "path": "~", "id": "d"}
            ]}"#,
        );
        let ids: Vec<_> = cfg.resources.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["d"]);
        assert_eq!(warns.len(), 3, "{warns:?}");
        assert!(warns[0].contains("'cloud'"), "{warns:?}");
    }

    #[test]
    fn mcp_display_names() {
        assert_eq!(mcp(McpPlace::Local, "~").display_name(), "MCP (ローカル)");
        let mut r = mcp(McpPlace::Ssh, "~");
        r.host = "srv".into();
        assert_eq!(r.display_name(), "MCP (srv)");
        r.name = "開発機".into();
        assert_eq!(r.display_name(), "開発機");
    }

    #[test]
    fn test_unknown_appearance_falls_back_to_system() {
        let iso = isolated();
        write_config(&iso, &json!({"appearance": "blue"}).to_string());
        assert_eq!(Config::at(LIN, &iso.env).load().appearance, "system");
    }

    #[test]
    fn test_remove_drops_location() {
        let mut cfg = Config::new("/nonexistent/config.json");
        let r = local("/tmp");
        cfg.add(r.clone());
        cfg.location(&r.id).path = "a".into();
        cfg.remove(&r.id);
        assert!(!cfg.locations.contains_key(&r.id) && cfg.resources.is_empty());
    }

    #[test]
    fn test_move() {
        let mut cfg = Config::new("/nonexistent/config.json");
        let rs: Vec<_> = (0..3).map(|i| local(&format!("/{i}"))).collect();
        for r in &rs {
            cfg.add(r.clone());
        }
        let paths = |c: &Config| {
            c.resources
                .iter()
                .map(|r| r.path.clone())
                .collect::<Vec<_>>()
        };
        cfg.move_resource(&rs[2].id, -1);
        assert_eq!(paths(&cfg), ["/0", "/2", "/1"]);
        cfg.move_resource(&rs[0].id, -5);
        assert_eq!(cfg.resources[0].path, "/0");
    }

    #[test]
    fn test_broken_file_is_ignored() {
        let iso = isolated();
        write_config(&iso, "{broken");
        assert!(Config::at(LIN, &iso.env).load().resources.is_empty());
        // 警告が返る
        let mut cfg = Config::at(LIN, &iso.env);
        assert_eq!(cfg.apply_json("{broken").len(), 1);
    }

    #[test]
    fn test_unknown_type_rejected() {
        assert!(Resource::from_value(&json!({"type": "ftp"})).is_err());
        assert!(Resource::from_value(&json!({})).is_err());
        assert!(Resource::from_value(&json!("local")).is_err());
        // 読み込みでは、不正なリソースだけを飛ばす
        let mut cfg = Config::new("/x");
        let w = cfg.apply_json(
            &json!({"resources": [{"type": "ftp"}, 3, {"type": "local", "path": "/p"}]})
                .to_string(),
        );
        assert_eq!(w.len(), 2);
        assert_eq!(cfg.resources.len(), 1);
        assert_eq!(cfg.resources[0].path, "/p");
    }

    #[test]
    fn test_display_name() {
        let mut r = Resource::new(ResourceType::Ssh);
        r.host = "h".into();
        assert_eq!(r.display_name(), "h:~");
        let mut r = local("/p");
        r.name = "N".into();
        assert_eq!(r.display_name(), "N");
    }

    // xviewer は pytest の parametrize で ["missing", "yes", 1, None] を試す
    #[test]
    fn test_markdown_line_numbers_defaults_to_true() {
        for value in [None, Some(json!("yes")), Some(json!(1)), Some(Value::Null)] {
            let iso = isolated();
            let data = match value {
                None => json!({}),
                Some(v) => json!({"markdown_line_numbers": v}),
            };
            write_config(&iso, &data.to_string());
            assert!(Config::at(LIN, &iso.env).load().markdown_line_numbers);
        }
    }

    #[test]
    fn test_data_dir_from_env() {
        let iso = isolated();
        assert_eq!(osdep::data_dir(LIN, &iso.env), iso.dir.join("data"));
    }

    #[test]
    fn test_data_dir_xdg() {
        let t = tempfile::tempdir().unwrap();
        let xdg = t.path().join("xdg");
        let env = Env::new(t.path()).with("XDG_DATA_HOME", xdg.to_str().unwrap());
        assert_eq!(osdep::data_dir(LIN, &env), xdg.join("rviewer"));
        // XDG_DATA_HOME が無ければ ~/.local/share
        assert_eq!(
            osdep::data_dir(LIN, &Env::new(t.path())),
            t.path().join(".local").join("share").join("rviewer")
        );
    }

    #[test]
    fn test_data_dir_windows() {
        let t = tempfile::tempdir().unwrap();
        let env = Env::new(t.path())
            .with("LOCALAPPDATA", t.path().join("local").to_str().unwrap())
            // Windows では使わない
            .with("XDG_DATA_HOME", t.path().join("xdg").to_str().unwrap());
        assert_eq!(
            osdep::data_dir(WIN, &env),
            t.path().join("local").join("rviewer")
        );
    }

    // xviewer は ["missing", "bogus", 1, None] を試す
    #[test]
    fn test_markdown_html_defaults_to_safe() {
        for value in [
            None,
            Some(json!("bogus")),
            Some(json!(1)),
            Some(Value::Null),
        ] {
            let iso = isolated();
            let data = match value {
                None => json!({}),
                Some(v) => json!({"markdown_html": v}),
            };
            write_config(&iso, &data.to_string());
            assert_eq!(Config::at(LIN, &iso.env).load().markdown_html, "safe");
            assert_eq!(Config::new("/x").markdown_html, "safe");
        }
    }

    #[test]
    fn test_normalize_markdown_html() {
        for m in ["text", "safe", "raw"] {
            assert_eq!(normalize_markdown_html(Some(&json!(m))), m);
        }
        for bad in [
            Value::Null,
            json!(""),
            json!("bogus"),
            json!("RAW"),
            json!(1),
            json!(true),
            json!(["raw"]),
        ] {
            assert_eq!(normalize_markdown_html(Some(&bad)), "safe");
        }
        assert_eq!(normalize_markdown_html(None), "safe");
    }

    // ---- xviewer の test_config.py に無い、Rust 版で足したもの ----

    #[test]
    fn missing_id_gets_uuid4_hex() {
        let r = Resource::from_value(&json!({"type": "local", "path": "/p"})).unwrap();
        assert_eq!(r.id.len(), 32);
        assert!(
            r.id.bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        );
        let r2 = Resource::from_value(&json!({"type": "local"})).unwrap();
        assert_ne!(r.id, r2.id);
        let r3 = Resource::from_value(&json!({"type": "git", "id": "abc"})).unwrap();
        assert_eq!(r3.id, "abc");
    }

    #[test]
    fn geometry_keeps_size_only() {
        assert_eq!(normalize_geometry("1000x650"), "1000x650");
        assert_eq!(normalize_geometry("1000x650+10+20"), "1000x650");
        assert_eq!(normalize_geometry("1000x650-10+20"), "1000x650");
        assert_eq!(normalize_geometry("1000x650+-5+-5"), "1000x650");
        assert_eq!(normalize_geometry(""), "");
        assert_eq!(normalize_geometry("garbage"), "");
        assert_eq!(normalize_geometry("x650"), "");
        let iso = isolated();
        write_config(&iso, &json!({"geometry": "900x600+1+2"}).to_string());
        let cfg = Config::at(LIN, &iso.env).load();
        assert_eq!(cfg.geometry, "900x600");
        assert!(cfg.to_json().contains("\"geometry\": \"900x600\""));
    }

    #[test]
    fn window_position_roundtrip() {
        let iso = isolated();
        let display = |x, y, width, height| Display {
            x,
            y,
            width,
            height,
        };
        let (main, left) = (display(0, 0, 1920, 1080), display(-2560, -200, 2560, 1440));
        let mut cfg = Config::at(LIN, &iso.env);
        cfg.geometry = "900x600".into();
        cfg.window_position = Some(WindowPosition::new(-120, 80, vec![main, left]));
        cfg.save().unwrap();

        let v: Value = serde_json::from_str(&fs::read_to_string(&cfg.path).unwrap()).unwrap();
        assert_eq!(
            v["window_position"],
            json!({
                "x": -120,
                "y": 80,
                "displays": [
                    {"x": -2560, "y": -200, "width": 2560, "height": 1440},
                    {"x": 0, "y": 0, "width": 1920, "height": 1080},
                ],
            })
        );
        assert_eq!(v["geometry"], "900x600");
        assert_eq!(Config::at(LIN, &iso.env).load(), cfg);

        // 並びが違うファイルも、読むときに並べ替える
        let mut v = v;
        v["window_position"]["displays"]
            .as_array_mut()
            .unwrap()
            .reverse();
        write_config(&iso, &v.to_string());
        assert_eq!(Config::at(LIN, &iso.env).load(), cfg);
    }

    #[test]
    fn window_position_is_omitted_when_none() {
        let mut cfg = Config::new("/x");
        // geometry の位置は、構成が分からないので使わない
        assert!(
            cfg.apply_json(&json!({"geometry": "900x600+1+2"}).to_string())
                .is_empty()
        );
        assert_eq!(cfg.geometry, "900x600");
        assert_eq!(cfg.window_position, None);
        assert!(!cfg.to_json().contains("window_position"));
    }

    #[test]
    fn window_position_of_wrong_shape_is_ignored() {
        let good = json!({
            "x": 1, "y": 2,
            "displays": [{"x": 0, "y": 0, "width": 1920, "height": 1080}],
        });
        let load = |v: &Value| {
            let mut cfg = Config::new("/x");
            let warns = cfg.apply_json(&json!({"window_position": v}).to_string());
            assert!(warns.is_empty(), "{v}");
            cfg.window_position
        };
        assert!(load(&good).is_some());

        for bad in [
            Value::Null,
            json!("1x2"),
            json!(5),
            json!({}),
            json!([1, 2, [[0, 0, 1920, 1080]]]),
        ] {
            assert_eq!(load(&bad), None, "{bad}");
        }
        let over = i64::from(i32::MAX) + 1;
        let under = i64::from(i32::MIN) - 1;
        let cases = [
            ("/x", json!("1")),
            ("/x", Value::Null),
            ("/x", json!(1.5)),
            ("/x", json!(over)),
            ("/y", json!(under)),
            ("/y", json!(true)),
            ("/displays", json!([])),
            ("/displays", json!({"x": 0})),
            ("/displays", Value::Null),
            ("/displays/0", json!([0, 0, 1920, 1080])),
            ("/displays/0", json!({"x": 0, "y": 0, "width": 1920})),
            ("/displays/0/x", json!("0")),
            ("/displays/0/y", json!(over)),
            ("/displays/0/width", json!(0)),
            ("/displays/0/width", json!(-1920)),
            ("/displays/0/height", json!(0)),
            ("/displays/0/height", json!(i64::from(u32::MAX) + 1)),
        ];
        for (at, value) in cases {
            let mut bad = good.clone();
            *bad.pointer_mut(at).unwrap() = value;
            assert_eq!(load(&bad), None, "{bad}");
        }
    }

    #[test]
    fn save_format_and_defaults() {
        let iso = isolated();
        let mut cfg = Config::at(LIN, &iso.env);
        let mut r = local("/日本語");
        r.id = "i1".into();
        cfg.add(r);
        cfg.location("i1").path = "a".into();
        cfg.location("gone").path = "b".into(); // 存在しないリソースは保存しない
        cfg.save().unwrap();
        let text = fs::read_to_string(iso.dir.join("config.json")).unwrap();
        assert!(text.ends_with("}\n"));
        assert!(text.contains("\n  \"resources\": ["));
        assert!(text.contains("/日本語")); // ensure_ascii=False 相当
        assert!(!text.contains("gone"));
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["resources"][0]["type"], "local");
        assert_eq!(v["markdown_html"], "safe");
        assert_eq!(v["memo_command"], "xmemo");
        assert_eq!(v["appearance"], "system");
        assert_eq!(v["sash"], 0);
        // 一時ファイルが残らない
        let names: Vec<_> = fs::read_dir(&iso.dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["config.json"]);
    }

    // Windows では、置き換え先をほかが開いていると `persist` での置き換えは失敗する
    #[test]
    fn save_while_reader_has_file_open() {
        let iso = isolated();
        let mut cfg = Config::at(LIN, &iso.env);
        cfg.save().unwrap();
        let reader = fs::File::open(&cfg.path).unwrap();
        cfg.show_hidden = true;
        cfg.save().unwrap();
        drop(reader);
        assert!(Config::at(LIN, &iso.env).load().show_hidden);
        let names: Vec<_> = fs::read_dir(&iso.dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["config.json"]);
    }

    #[test]
    fn save_failure_leaves_no_temp() {
        let iso = isolated();
        let cfg = Config::at(LIN, &iso.env);
        // 置き換え先が空でないフォルダなら、どの OS でも置き換えは失敗する
        fs::create_dir_all(&cfg.path).unwrap();
        fs::write(cfg.path.join("x"), "x").unwrap();
        assert!(cfg.save().is_err());
        let names: Vec<_> = fs::read_dir(&iso.dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["config.json"]);
    }

    #[test]
    fn memo_command_defaults_to_xmemo() {
        for data in [
            json!({}),
            json!({"memo_command": ""}),
            json!({"memo_command": null}),
        ] {
            let iso = isolated();
            write_config(&iso, &data.to_string());
            let cfg = Config::at(LIN, &iso.env).load();
            assert_eq!(cfg.memo_command, "xmemo", "{data}");
        }
    }

    // 保存されている値は、前の版の既定の memo でも置き換えない
    #[test]
    fn saved_memo_command_is_kept() {
        for cmd in [
            "memo",
            "memo --new {file}",
            "gedit {file}",
            "C:\\tools\\memo.exe",
        ] {
            let iso = isolated();
            write_config(&iso, &json!({"memo_command": cmd}).to_string());
            let cfg = Config::at(LIN, &iso.env).load();
            assert_eq!(cfg.memo_command, cmd);
            cfg.save().unwrap();
            assert_eq!(Config::at(LIN, &iso.env).load().memo_command, cmd);
        }
    }

    #[test]
    fn lenient_types() {
        let mut cfg = Config::new("/x");
        let w = cfg.apply_json(
            &json!({
                "resources": {"not": "a list"},
                "locations": {"a": "str", "b": {"path": 5, "branch": null}},
                "show_hidden": 1,
                "memo_command": "",
                "geometry": 5,
                "sash": "abc",
            })
            .to_string(),
        );
        assert!(w.is_empty());
        assert!(cfg.resources.is_empty());
        assert_eq!(cfg.locations.len(), 1);
        assert_eq!(cfg.locations["b"].path, "5");
        assert_eq!(cfg.locations["b"].branch, "");
        assert!(cfg.show_hidden);
        assert_eq!(cfg.memo_command, "xmemo");
        assert_eq!(cfg.geometry, "");
        assert_eq!(cfg.sash, 0);
        let mut cfg = Config::new("/x");
        cfg.apply_json(&json!({"sash": 312}).to_string());
        assert_eq!(cfg.sash, 312);
        // 最上位がオブジェクトでない
        let mut cfg = Config::new("/x");
        assert_eq!(cfg.apply_json("[1]").len(), 1);
    }
}
