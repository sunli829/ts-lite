//! Embedded CSS (with 5 built-in color themes + `auto`) and zero-dependency
//! vanilla JS for live theme switching, `Ctrl+K` / `/` instant fuzzy search,
//! copy-to-clipboard, scroll-spy TOC, and responsive navigation.

pub const STYLE_CSS: &str = r#"/* ts-lite API Documentation Stylesheet */
:root,
[data-theme="light"] {
  --bg: #ffffff;
  --bg-alt: #f8fafc;
  --bg-card: #ffffff;
  --bg-code: #f1f5f9;
  --bg-hover: #f1f5f9;
  --border: #e2e8f0;
  --border-strong: #cbd5e1;
  --text: #0f172a;
  --text-muted: #475569;
  --text-subtle: #64748b;
  --accent: #2563eb;
  --accent-soft: rgba(37, 99, 235, 0.1);
  --accent-hover: #1d4ed8;
  --shadow: 0 1px 3px rgba(15, 23, 42, 0.06), 0 1px 2px rgba(15, 23, 42, 0.04);
  --shadow-lg: 0 20px 45px rgba(15, 23, 42, 0.16);
  --tok-kw: #7c3aed;
  --tok-prim: #0284c7;
  --tok-type: #0f766e;
  --tok-fn: #2563eb;
  --tok-str: #15803d;
  --tok-num: #c2410c;
  --tok-com: #64748b;
  --badge-class-bg: #dbeafe; --badge-class-fg: #1d4ed8;
  --badge-iface-bg: #ccfbf1; --badge-iface-fg: #0f766e;
  --badge-fn-bg: #ede9fe; --badge-fn-fg: #6d28d9;
  --badge-type-bg: #fef3c7; --badge-type-fg: #b45309;
  --badge-enum-bg: #fce7f3; --badge-enum-fg: #be185d;
  --badge-ns-bg: #e0e7ff; --badge-ns-fg: #4338ca;
  --badge-var-bg: #dcfce7; --badge-var-fg: #15803d;
  --warn-bg: #fffbeb; --warn-border: #f59e0b; --warn-fg: #92400e;
  --danger-bg: #fef2f2; --danger-border: #ef4444; --danger-fg: #991b1b;
}

[data-theme="dark"] {
  --bg: #0b1120;
  --bg-alt: #0f172a;
  --bg-card: #111c33;
  --bg-code: #0d1629;
  --bg-hover: #1e293b;
  --border: #1e293b;
  --border-strong: #334155;
  --text: #e2e8f0;
  --text-muted: #94a3b8;
  --text-subtle: #64748b;
  --accent: #60a5fa;
  --accent-soft: rgba(96, 165, 250, 0.14);
  --accent-hover: #93c5fd;
  --shadow: 0 1px 3px rgba(0, 0, 0, 0.35);
  --shadow-lg: 0 24px 55px rgba(0, 0, 0, 0.55);
  --tok-kw: #c084fc;
  --tok-prim: #38bdf8;
  --tok-type: #2dd4bf;
  --tok-fn: #60a5fa;
  --tok-str: #86efac;
  --tok-num: #fb923c;
  --tok-com: #64748b;
  --badge-class-bg: rgba(59, 130, 246, 0.2); --badge-class-fg: #93c5fd;
  --badge-iface-bg: rgba(20, 184, 166, 0.2); --badge-iface-fg: #5eead4;
  --badge-fn-bg: rgba(168, 85, 247, 0.2); --badge-fn-fg: #d8b4fe;
  --badge-type-bg: rgba(245, 158, 11, 0.2); --badge-type-fg: #fcd34d;
  --badge-enum-bg: rgba(236, 72, 153, 0.2); --badge-enum-fg: #f9a8d4;
  --badge-ns-bg: rgba(99, 102, 241, 0.22); --badge-ns-fg: #a5b4fc;
  --badge-var-bg: rgba(34, 197, 94, 0.2); --badge-var-fg: #86efac;
  --warn-bg: rgba(245, 158, 11, 0.12); --warn-border: #d97706; --warn-fg: #fcd34d;
  --danger-bg: rgba(239, 68, 68, 0.12); --danger-border: #ef4444; --danger-fg: #fca5a5;
}

[data-theme="tokyo-night"] {
  --bg: #1a1b26;
  --bg-alt: #16161e;
  --bg-card: #1f2335;
  --bg-code: #16161e;
  --bg-hover: #292e42;
  --border: #292e42;
  --border-strong: #3b4261;
  --text: #c0caf5;
  --text-muted: #9aa5ce;
  --text-subtle: #565f89;
  --accent: #7aa2f7;
  --accent-soft: rgba(122, 162, 247, 0.16);
  --accent-hover: #89ddff;
  --shadow: 0 2px 6px rgba(0, 0, 0, 0.35);
  --shadow-lg: 0 24px 55px rgba(0, 0, 0, 0.6);
  --tok-kw: #bb9af7;
  --tok-prim: #7dcfff;
  --tok-type: #2ac3de;
  --tok-fn: #7aa2f7;
  --tok-str: #9ece6a;
  --tok-num: #ff9e64;
  --tok-com: #565f89;
  --badge-class-bg: rgba(122, 162, 247, 0.2); --badge-class-fg: #7aa2f7;
  --badge-iface-bg: rgba(42, 195, 222, 0.2); --badge-iface-fg: #2ac3de;
  --badge-fn-bg: rgba(187, 154, 247, 0.2); --badge-fn-fg: #bb9af7;
  --badge-type-bg: rgba(224, 175, 104, 0.2); --badge-type-fg: #e0af68;
  --badge-enum-bg: rgba(247, 118, 142, 0.2); --badge-enum-fg: #f7768e;
  --badge-ns-bg: rgba(125, 207, 255, 0.18); --badge-ns-fg: #7dcfff;
  --badge-var-bg: rgba(158, 206, 106, 0.2); --badge-var-fg: #9ece6a;
  --warn-bg: rgba(224, 175, 104, 0.13); --warn-border: #e0af68; --warn-fg: #e0af68;
  --danger-bg: rgba(247, 118, 142, 0.13); --danger-border: #f7768e; --danger-fg: #f7768e;
}

[data-theme="solarized"] {
  --bg: #fdf6e3;
  --bg-alt: #f5eed8;
  --bg-card: #fffdf5;
  --bg-code: #eee8d5;
  --bg-hover: #eee8d5;
  --border: #e1d9c1;
  --border-strong: #cbbfa0;
  --text: #073642;
  --text-muted: #586e75;
  --text-subtle: #657b83;
  --accent: #268bd2;
  --accent-soft: rgba(38, 139, 210, 0.12);
  --accent-hover: #1a6da8;
  --shadow: 0 1px 3px rgba(7, 54, 66, 0.07);
  --shadow-lg: 0 20px 45px rgba(7, 54, 66, 0.18);
  --tok-kw: #859900;
  --tok-prim: #268bd2;
  --tok-type: #2aa198;
  --tok-fn: #6c71c4;
  --tok-str: #2aa198;
  --tok-num: #d33682;
  --tok-com: #93a1a1;
  --badge-class-bg: rgba(38, 139, 210, 0.16); --badge-class-fg: #1b6ca8;
  --badge-iface-bg: rgba(42, 161, 152, 0.16); --badge-iface-fg: #1c7c75;
  --badge-fn-bg: rgba(108, 113, 196, 0.16); --badge-fn-fg: #5156a8;
  --badge-type-bg: rgba(181, 137, 0, 0.16); --badge-type-fg: #8c6a00;
  --badge-enum-bg: rgba(211, 54, 130, 0.16); --badge-enum-fg: #a62463;
  --badge-ns-bg: rgba(203, 75, 22, 0.16); --badge-ns-fg: #a83c10;
  --badge-var-bg: rgba(133, 153, 0, 0.16); --badge-var-fg: #667500;
  --warn-bg: rgba(181, 137, 0, 0.12); --warn-border: #b58900; --warn-fg: #7a5c00;
  --danger-bg: rgba(220, 50, 47, 0.1); --danger-border: #dc322f; --danger-fg: #a3201e;
}

[data-theme="forest"] {
  --bg: #0d1612;
  --bg-alt: #0a120f;
  --bg-card: #12201a;
  --bg-code: #0c1713;
  --bg-hover: #1b3027;
  --border: #1d3229;
  --border-strong: #2d4c3f;
  --text: #e2efe8;
  --text-muted: #98b5a7;
  --text-subtle: #668576;
  --accent: #34d399;
  --accent-soft: rgba(52, 211, 153, 0.14);
  --accent-hover: #6ee7b7;
  --shadow: 0 2px 6px rgba(0, 0, 0, 0.4);
  --shadow-lg: 0 24px 55px rgba(0, 0, 0, 0.65);
  --tok-kw: #a78bfa;
  --tok-prim: #38bdf8;
  --tok-type: #34d399;
  --tok-fn: #60a5fa;
  --tok-str: #bef264;
  --tok-num: #fbbf24;
  --tok-com: #5c7a6c;
  --badge-class-bg: rgba(52, 211, 153, 0.18); --badge-class-fg: #6ee7b7;
  --badge-iface-bg: rgba(56, 189, 248, 0.18); --badge-iface-fg: #7dd3fc;
  --badge-fn-bg: rgba(167, 139, 250, 0.2); --badge-fn-fg: #c4b5fd;
  --badge-type-bg: rgba(251, 191, 36, 0.2); --badge-type-fg: #fde68a;
  --badge-enum-bg: rgba(244, 114, 182, 0.2); --badge-enum-fg: #f9a8d4;
  --badge-ns-bg: rgba(96, 165, 250, 0.2); --badge-ns-fg: #93c5fd;
  --badge-var-bg: rgba(163, 230, 53, 0.18); --badge-var-fg: #bef264;
  --warn-bg: rgba(251, 191, 36, 0.12); --warn-border: #f59e0b; --warn-fg: #fde68a;
  --danger-bg: rgba(248, 113, 113, 0.12); --danger-border: #ef4444; --danger-fg: #fca5a5;
}

* { box-sizing: border-box; }
html { scroll-behavior: smooth; scroll-padding-top: 76px; }
body {
  margin: 0;
  font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", "Inter", Roboto, "Helvetica Neue", Arial, sans-serif;
  font-size: 15px;
  line-height: 1.65;
  color: var(--text);
  background: var(--bg);
  -webkit-font-smoothing: antialiased;
}

code, pre, .sig, .kbd {
  font-family: "JetBrains Mono", "Fira Code", "Cascadia Code", ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
}

a { color: var(--accent); text-decoration: none; }
a:hover { color: var(--accent-hover); text-decoration: underline; }

/* Top Header */
.topbar {
  position: sticky;
  top: 0;
  z-index: 40;
  height: 58px;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 14px;
  padding: 0 20px;
  background: var(--bg-alt);
  border-bottom: 1px solid var(--border);
  backdrop-filter: blur(10px);
}
.topbar-left { display: flex; align-items: center; gap: 12px; min-width: 0; }
.menu-btn {
  display: none;
  background: transparent;
  border: 1px solid var(--border);
  color: var(--text);
  border-radius: 8px;
  padding: 5px 9px;
  cursor: pointer;
  font-size: 16px;
}
.brand {
  display: inline-flex;
  align-items: center;
  gap: 9px;
  font-weight: 700;
  font-size: 16px;
  color: var(--text);
  white-space: nowrap;
  text-decoration: none !important;
}
.brand-logo {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 28px;
  height: 28px;
  border-radius: 8px;
  background: var(--accent);
  color: #fff;
  font-size: 13px;
  font-weight: 800;
  letter-spacing: -0.5px;
}
.topbar-right { display: flex; align-items: center; gap: 10px; }

.search-trigger {
  display: inline-flex;
  align-items: center;
  gap: 10px;
  padding: 6px 12px;
  min-width: 230px;
  background: var(--bg);
  border: 1px solid var(--border);
  border-radius: 9px;
  color: var(--text-subtle);
  cursor: pointer;
  font-size: 13.5px;
  transition: border-color 0.15s, box-shadow 0.15s;
}
.search-trigger:hover {
  border-color: var(--accent);
  box-shadow: 0 0 0 3px var(--accent-soft);
}
.search-trigger .spacer { flex: 1; }
.kbd {
  font-size: 11px;
  padding: 1px 6px;
  border-radius: 5px;
  background: var(--bg-alt);
  border: 1px solid var(--border-strong);
  color: var(--text-muted);
}

.theme-select {
  appearance: none;
  background: var(--bg);
  color: var(--text);
  border: 1px solid var(--border);
  border-radius: 9px;
  padding: 6px 28px 6px 11px;
  font-size: 13px;
  font-weight: 500;
  cursor: pointer;
  background-image: linear-gradient(45deg, transparent 50%, var(--text-muted) 50%),
    linear-gradient(135deg, var(--text-muted) 50%, transparent 50%);
  background-position: calc(100% - 14px) 50%, calc(100% - 9px) 50%;
  background-size: 5px 5px, 5px 5px;
  background-repeat: no-repeat;
}
.theme-select:hover { border-color: var(--accent); }

/* Main 3-column Layout */
.layout {
  display: grid;
  grid-template-columns: 270px minmax(0, 1fr) 230px;
  min-height: calc(100vh - 58px);
}
.layout.no-toc,
.layout.shell-layout {
  grid-template-columns: 270px minmax(0, 1fr);
}
.shell-main {
  min-width: 0;
  height: calc(100vh - 58px);
  overflow-y: auto;
}
.shell-main.has-frame {
  overflow: hidden;
}
.doc-frame {
  display: none;
  width: 100%;
  height: 100%;
  border: 0;
  background: var(--bg);
}
.shell-main.has-frame .doc-frame { display: block; }
.shell-main.has-frame #overview { display: none; }
.nav-pinned-wrap {
  margin-bottom: 14px;
  padding-bottom: 12px;
  border-bottom: 1px solid var(--border);
}
.nav-pinned { font-weight: 600; }
html[data-embedded="1"] .topbar,
html[data-embedded="1"] .sidebar { display: none !important; }
html[data-embedded="1"] .layout {
  grid-template-columns: minmax(0, 1fr) 230px;
  min-height: 100vh;
}
html[data-embedded="1"] .layout.no-toc {
  grid-template-columns: minmax(0, 1fr);
}
html[data-embedded="1"] .toc {
  top: 0;
  height: 100vh;
}

/* Sidebar */
.sidebar {
  position: sticky;
  top: 58px;
  height: calc(100vh - 58px);
  overflow-y: auto;
  padding: 16px 14px 32px;
  background: var(--bg-alt);
  border-right: 1px solid var(--border);
}
.sidebar-filter {
  width: 100%;
  padding: 7px 10px;
  margin-bottom: 14px;
  background: var(--bg);
  color: var(--text);
  border: 1px solid var(--border);
  border-radius: 8px;
  font-size: 13px;
}
.sidebar-filter:focus {
  outline: none;
  border-color: var(--accent);
  box-shadow: 0 0 0 3px var(--accent-soft);
}
.nav-group { margin-bottom: 14px; }
.nav-group-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  width: 100%;
  background: transparent;
  border: none;
  padding: 5px 8px;
  font-size: 11.5px;
  font-weight: 700;
  text-transform: uppercase;
  letter-spacing: 0.06em;
  color: var(--text-subtle);
  cursor: pointer;
}
.nav-group-header:hover { color: var(--text); }
.nav-group-count {
  font-size: 11px;
  font-weight: 600;
  padding: 0 6px;
  border-radius: 10px;
  background: var(--bg-hover);
  color: var(--text-muted);
}
.nav-group.collapsed .nav-list { display: none; }
.nav-list { list-style: none; margin: 4px 0 0; padding: 0; }
.nav-link {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 6px 10px;
  border-radius: 7px;
  font-size: 13.5px;
  color: var(--text-muted);
  text-decoration: none !important;
  transition: background 0.12s, color 0.12s;
}
.nav-link:hover { background: var(--bg-hover); color: var(--text); }
.nav-link.active {
  background: var(--accent-soft);
  color: var(--accent);
  font-weight: 600;
}
.nav-link-name { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.nav-link-count { font-size: 11px; color: var(--text-subtle); }

/* Content area */
.content {
  padding: 32px 44px 72px;
  max-width: 980px;
  width: 100%;
  margin: 0 auto;
}

.breadcrumb {
  display: flex;
  align-items: center;
  gap: 7px;
  font-size: 13px;
  color: var(--text-subtle);
  margin-bottom: 10px;
}
.page-header {
  padding-bottom: 20px;
  margin-bottom: 26px;
  border-bottom: 1px solid var(--border);
}
.page-title-row {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 12px;
}
.page-title {
  margin: 0;
  font-size: 30px;
  font-weight: 800;
  letter-spacing: -0.025em;
  line-height: 1.2;
}
.cat-pill {
  font-size: 11.5px;
  font-weight: 600;
  padding: 3px 10px;
  border-radius: 999px;
  background: var(--accent-soft);
  color: var(--accent);
}
.source-tag {
  margin-top: 6px;
  font-size: 12.5px;
  color: var(--text-subtle);
}

/* Kind Filter Bar */
.filter-bar {
  display: flex;
  flex-wrap: wrap;
  gap: 7px;
  margin-bottom: 24px;
}
.filter-pill {
  padding: 4px 11px;
  border-radius: 999px;
  border: 1px solid var(--border);
  background: var(--bg-card);
  color: var(--text-muted);
  font-size: 12.5px;
  font-weight: 500;
  cursor: pointer;
  transition: all 0.12s;
}
.filter-pill:hover { border-color: var(--accent); color: var(--text); }
.filter-pill.active {
  background: var(--accent);
  border-color: var(--accent);
  color: #fff;
}

/* Landing Hero & Stats */
.hero {
  padding: 28px 30px;
  border-radius: 14px;
  background: linear-gradient(135deg, var(--accent-soft), var(--bg-alt));
  border: 1px solid var(--border);
  margin-bottom: 28px;
}
.hero h1 { margin: 0 0 8px; font-size: 30px; letter-spacing: -0.025em; }
.hero p { margin: 0 0 18px; color: var(--text-muted); font-size: 15.5px; }
.stats-grid {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(125px, 1fr));
  gap: 12px;
}
.stat-card {
  padding: 12px 14px;
  border-radius: 10px;
  background: var(--bg-card);
  border: 1px solid var(--border);
}
.stat-value { font-size: 22px; font-weight: 800; color: var(--text); line-height: 1.2; }
.stat-label { font-size: 12px; color: var(--text-subtle); margin-top: 2px; }

.module-grid {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(260px, 1fr));
  gap: 14px;
  margin: 14px 0 32px;
}
.module-card {
  display: flex;
  flex-direction: column;
  gap: 6px;
  padding: 16px 18px;
  border-radius: 11px;
  background: var(--bg-card);
  border: 1px solid var(--border);
  box-shadow: var(--shadow);
  text-decoration: none !important;
  transition: transform 0.12s, border-color 0.15s, box-shadow 0.15s;
}
.module-card:hover {
  transform: translateY(-2px);
  border-color: var(--accent);
  box-shadow: 0 6px 20px rgba(0, 0, 0, 0.08);
}
.module-card-title {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  font-weight: 700;
  font-size: 15px;
  color: var(--text);
}
.module-card-desc {
  font-size: 13px;
  color: var(--text-muted);
  line-height: 1.5;
  display: -webkit-box;
  -webkit-line-clamp: 2;
  -webkit-box-orient: vertical;
  overflow: hidden;
}
.module-card-meta { font-size: 11.5px; color: var(--text-subtle); margin-top: auto; padding-top: 4px; }

/* Sections & Symbol Cards */
.section-heading {
  margin: 34px 0 14px;
  font-size: 18px;
  font-weight: 700;
  color: var(--text);
  display: flex;
  align-items: center;
  gap: 8px;
}
.item-card {
  margin-bottom: 22px;
  border-radius: 12px;
  background: var(--bg-card);
  border: 1px solid var(--border);
  box-shadow: var(--shadow);
  overflow: hidden;
}
.item-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: 10px;
  padding: 14px 18px;
  background: var(--bg-alt);
  border-bottom: 1px solid var(--border);
}
.item-title-group { display: flex; align-items: center; flex-wrap: wrap; gap: 9px; }
.item-name {
  margin: 0;
  font-size: 18px;
  font-weight: 700;
  color: var(--text);
}
.anchor-link {
  color: var(--text-subtle);
  font-weight: 500;
  opacity: 0;
  transition: opacity 0.12s;
  text-decoration: none !important;
}
.item-header:hover .anchor-link,
.member-header:hover .anchor-link { opacity: 1; }
.line-badge { font-size: 11.5px; color: var(--text-subtle); }

.badge {
  display: inline-block;
  font-size: 11px;
  font-weight: 700;
  padding: 2px 8px;
  border-radius: 6px;
  text-transform: uppercase;
  letter-spacing: 0.03em;
}
.badge-class { background: var(--badge-class-bg); color: var(--badge-class-fg); }
.badge-interface { background: var(--badge-iface-bg); color: var(--badge-iface-fg); }
.badge-function { background: var(--badge-fn-bg); color: var(--badge-fn-fg); }
.badge-type { background: var(--badge-type-bg); color: var(--badge-type-fg); }
.badge-enum { background: var(--badge-enum-bg); color: var(--badge-enum-fg); }
.badge-namespace { background: var(--badge-ns-bg); color: var(--badge-ns-fg); }
.badge-var { background: var(--badge-var-bg); color: var(--badge-var-fg); }
.mod-badge {
  font-size: 11px;
  font-weight: 600;
  padding: 1px 7px;
  border-radius: 5px;
  background: var(--bg-hover);
  color: var(--text-muted);
  border: 1px solid var(--border);
}

.item-body { padding: 16px 20px 18px; }

.sig-box {
  padding: 11px 14px;
  margin-bottom: 14px;
  border-radius: 9px;
  background: var(--bg-code);
  border: 1px solid var(--border);
  font-size: 13.5px;
  line-height: 1.55;
  overflow-x: auto;
  white-space: pre-wrap;
  word-break: break-word;
}
.sig-overload { margin-top: -6px; border-top-style: dashed; }

/* Doc content & Tags */
.doc-prose p { margin: 0 0 10px; }
.doc-prose p:last-child { margin-bottom: 0; }
.doc-prose code {
  padding: 1.5px 5px;
  border-radius: 5px;
  background: var(--bg-code);
  border: 1px solid var(--border);
  font-size: 0.88em;
}
.doc-prose ul, .doc-prose ol { margin: 6px 0 12px; padding-left: 22px; }
.doc-prose li { margin-bottom: 4px; }
.doc-prose blockquote {
  margin: 10px 0;
  padding: 8px 14px;
  border-left: 3px solid var(--accent);
  background: var(--bg-alt);
  border-radius: 0 7px 7px 0;
  color: var(--text-muted);
}

.callout {
  margin: 12px 0;
  padding: 10px 14px;
  border-radius: 8px;
  border-left: 3.5px solid var(--warn-border);
  background: var(--warn-bg);
  color: var(--warn-fg);
  font-size: 13.5px;
}
.callout.danger {
  border-left-color: var(--danger-border);
  background: var(--danger-bg);
  color: var(--danger-fg);
}

.doc-section-label {
  margin: 14px 0 6px;
  font-size: 12px;
  font-weight: 700;
  text-transform: uppercase;
  letter-spacing: 0.05em;
  color: var(--text-subtle);
}

.param-table {
  width: 100%;
  border-collapse: collapse;
  margin: 6px 0 12px;
  font-size: 13.5px;
}
.param-table th, .param-table td {
  text-align: left;
  padding: 7px 10px;
  border-bottom: 1px solid var(--border);
  vertical-align: top;
}
.param-table th {
  font-size: 11.5px;
  text-transform: uppercase;
  letter-spacing: 0.04em;
  color: var(--text-subtle);
  background: var(--bg-alt);
}
.param-name { font-weight: 600; color: var(--text); white-space: nowrap; }

/* Code Blocks */
.code-block {
  margin: 10px 0 14px;
  border-radius: 9px;
  border: 1px solid var(--border);
  background: var(--bg-code);
  overflow: hidden;
}
.code-block-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 5px 12px;
  background: var(--bg-alt);
  border-bottom: 1px solid var(--border);
  font-size: 11.5px;
  color: var(--text-subtle);
}
.copy-btn {
  background: var(--bg);
  color: var(--text-muted);
  border: 1px solid var(--border);
  border-radius: 6px;
  padding: 2px 9px;
  font-size: 11.5px;
  cursor: pointer;
  transition: all 0.12s;
}
.copy-btn:hover { border-color: var(--accent); color: var(--accent); }
.code-block pre {
  margin: 0;
  padding: 12px 14px;
  overflow-x: auto;
  font-size: 13px;
  line-height: 1.55;
}

/* Members inside Class / Interface */
.members-group { margin-top: 18px; }
.members-group-title {
  margin: 0 0 10px;
  padding-bottom: 5px;
  border-bottom: 1px solid var(--border);
  font-size: 13px;
  font-weight: 700;
  text-transform: uppercase;
  letter-spacing: 0.05em;
  color: var(--text-subtle);
}
.member-item {
  padding: 12px 0;
  border-bottom: 1px solid var(--border);
}
.member-item:last-child { border-bottom: none; padding-bottom: 0; }
.member-header {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px;
  margin-bottom: 7px;
}
.member-name { font-weight: 700; font-size: 15px; color: var(--text); }

/* Right TOC */
.toc {
  position: sticky;
  top: 58px;
  height: calc(100vh - 58px);
  overflow-y: auto;
  padding: 24px 16px 32px;
  border-left: 1px solid var(--border);
}
.toc-title {
  font-size: 11.5px;
  font-weight: 700;
  text-transform: uppercase;
  letter-spacing: 0.06em;
  color: var(--text-subtle);
  margin-bottom: 10px;
}
.toc-list { list-style: none; margin: 0; padding: 0; }
.toc-link {
  display: block;
  padding: 4px 8px;
  border-left: 2px solid transparent;
  font-size: 13px;
  color: var(--text-muted);
  text-decoration: none !important;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.toc-link:hover { color: var(--text); }
.toc-link.active {
  color: var(--accent);
  border-left-color: var(--accent);
  font-weight: 600;
}

/* Syntax Tokens */
.tok-kw { color: var(--tok-kw); font-weight: 500; }
.tok-prim { color: var(--tok-prim); }
.tok-type { color: var(--tok-type); }
.tok-fn { color: var(--tok-fn); }
.tok-str { color: var(--tok-str); }
.tok-num { color: var(--tok-num); }
.tok-com { color: var(--tok-com); font-style: italic; }
.sym-link { text-decoration: none; border-bottom: 1px dotted var(--accent); }
.sym-link:hover { border-bottom-style: solid; text-decoration: none; }

/* Search Modal */
.search-backdrop {
  display: none;
  position: fixed;
  inset: 0;
  z-index: 100;
  background: rgba(2, 6, 23, 0.58);
  backdrop-filter: blur(4px);
  align-items: flex-start;
  justify-content: center;
  padding: 9vh 16px 24px;
}
.search-backdrop.open { display: flex; }
.search-modal {
  width: 100%;
  max-width: 640px;
  background: var(--bg-card);
  border: 1px solid var(--border-strong);
  border-radius: 14px;
  box-shadow: var(--shadow-lg);
  overflow: hidden;
  display: flex;
  flex-direction: column;
  max-height: 75vh;
}
.search-input-wrap {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 14px 16px;
  border-bottom: 1px solid var(--border);
}
.search-input {
  flex: 1;
  border: none;
  outline: none;
  background: transparent;
  color: var(--text);
  font-size: 16px;
}
.search-results {
  overflow-y: auto;
  padding: 8px;
}
.search-item {
  display: flex;
  flex-direction: column;
  gap: 2px;
  padding: 10px 12px;
  border-radius: 9px;
  text-decoration: none !important;
  color: var(--text);
}
.search-item:hover, .search-item.selected { background: var(--accent-soft); }
.search-item-top {
  display: flex;
  align-items: center;
  gap: 8px;
  font-weight: 600;
  font-size: 14px;
}
.search-item-mod {
  margin-left: auto;
  font-size: 12px;
  color: var(--text-subtle);
  font-weight: 400;
}
.search-item-desc {
  font-size: 12.5px;
  color: var(--text-muted);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.search-empty {
  padding: 28px 16px;
  text-align: center;
  color: var(--text-subtle);
  font-size: 14px;
}

.reexports-box {
  padding: 12px 16px;
  border-radius: 10px;
  background: var(--bg-alt);
  border: 1px solid var(--border);
  margin-bottom: 22px;
  font-size: 13.5px;
}

.footer {
  margin-top: 48px;
  padding-top: 18px;
  border-top: 1px solid var(--border);
  font-size: 12.5px;
  color: var(--text-subtle);
  display: flex;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: 8px;
}

/* Responsive */
@media (max-width: 1120px) {
  .layout { grid-template-columns: 250px minmax(0, 1fr); }
  .toc { display: none; }
}
@media (max-width: 820px) {
  .menu-btn { display: inline-flex; }
  .search-trigger { min-width: auto; }
  .search-trigger .search-placeholder, .search-trigger .kbd { display: none; }
  .layout { grid-template-columns: 1fr; }
  .sidebar {
    display: none;
    position: fixed;
    left: 0;
    right: 0;
    top: 58px;
    bottom: 0;
    z-index: 35;
    width: 100%;
    max-width: 320px;
    box-shadow: var(--shadow-lg);
  }
  .sidebar.open { display: block; }
  .content { padding: 22px 18px 56px; }
}
"#;

pub const APP_JS: &str = r##"(function () {
  var THEME_KEY = "tsl-doc-theme";
  var root = document.documentElement;
  var defaultTheme = root.getAttribute("data-default-theme") || "auto";

  function resolveTheme(choice) {
    if (choice === "auto") {
      return window.matchMedia && window.matchMedia("(prefers-color-scheme: dark)").matches
        ? "dark"
        : "light";
    }
    return choice;
  }

  function applyTheme(choice, persist) {
    var resolved = resolveTheme(choice);
    root.setAttribute("data-theme", resolved);
    if (persist) {
      try { localStorage.setItem(THEME_KEY, choice); } catch (e) {}
    }
    var sel = document.getElementById("theme-select");
    if (sel && sel.value !== choice) sel.value = choice;
    var frame = document.getElementById("doc-frame");
    if (frame && frame.contentWindow) {
      try { frame.contentWindow.postMessage({ type: "tsl-theme", theme: choice }, "*"); } catch (e) {}
    }
  }

  var saved = null;
  try { saved = localStorage.getItem(THEME_KEY); } catch (e) {}
  applyTheme(saved || defaultTheme, false);

  if (window.matchMedia) {
    window.matchMedia("(prefers-color-scheme: dark)").addEventListener("change", function () {
      var cur = null;
      try { cur = localStorage.getItem(THEME_KEY); } catch (e) {}
      if ((cur || defaultTheme) === "auto") applyTheme("auto", false);
    });
  }

  document.addEventListener("DOMContentLoaded", function () {
    var sel = document.getElementById("theme-select");
    if (sel) {
      sel.value = saved || defaultTheme;
      sel.addEventListener("change", function () { applyTheme(sel.value, true); });
    }

    // Mobile sidebar toggle
    var menuBtn = document.getElementById("menu-btn");
    var sidebar = document.getElementById("sidebar");
    if (menuBtn && sidebar) {
      menuBtn.addEventListener("click", function () {
        sidebar.classList.toggle("open");
      });
    }

    // Collapsible sidebar groups
    document.querySelectorAll(".nav-group-header").forEach(function (btn) {
      btn.addEventListener("click", function () {
        btn.parentElement.classList.toggle("collapsed");
      });
    });

    // Sidebar filter
    var navFilter = document.getElementById("sidebar-filter");
    if (navFilter) {
      navFilter.addEventListener("input", function () {
        var q = navFilter.value.trim().toLowerCase();
        document.querySelectorAll(".nav-list li").forEach(function (li) {
          var text = li.textContent.toLowerCase();
          li.style.display = !q || text.indexOf(q) !== -1 ? "" : "none";
        });
        document.querySelectorAll(".nav-pinned-wrap").forEach(function (w) {
          var text = w.textContent.toLowerCase();
          w.style.display = !q || text.indexOf(q) !== -1 ? "" : "none";
        });
        document.querySelectorAll(".nav-group").forEach(function (g) {
          if (q) g.classList.remove("collapsed");
        });
      });
    }

    // Persistent iframe shell (index.html) + embedded module page sync
    var isShell = root.getAttribute("data-shell") === "1";
    var isEmbedded = root.getAttribute("data-embedded") === "1";
    var shellMain = document.querySelector(".shell-main");
    var docFrame = document.getElementById("doc-frame");

    function setActiveNav(slug, scrollNav) {
      document.querySelectorAll(".nav-link").forEach(function (a) {
        var match = !!slug && a.getAttribute("data-slug") === slug;
        a.classList.toggle("active", match);
        if (match && scrollNav) {
          var grp = a.closest(".nav-group");
          if (grp) grp.classList.remove("collapsed");
          a.scrollIntoView({ block: "nearest" });
        }
      });
    }

    function openInFrame(slug, anchor, updateHash, scrollNav) {
      if (!docFrame || !shellMain) return;
      var url = "modules/" + slug + ".html" + (anchor ? "#" + anchor : "");
      shellMain.classList.add("has-frame");
      if (docFrame.getAttribute("data-current-url") !== url) {
        docFrame.setAttribute("data-current-url", url);
        docFrame.src = url;
      }
      setActiveNav(slug, !!scrollNav);
      if (sidebar) sidebar.classList.remove("open");
      if (updateHash) {
        var targetHash = "#" + slug + (anchor ? "/" + anchor : "");
        if (window.location.hash !== targetHash) {
          try { history.replaceState(null, "", targetHash); } catch (e) { window.location.hash = targetHash; }
        }
      }
    }

    function showOverview(updateHash) {
      if (!shellMain || !docFrame) return;
      shellMain.classList.remove("has-frame");
      setActiveNav(null, false);
      if (updateHash && window.location.hash) {
        try { history.replaceState(null, "", window.location.pathname + window.location.search); } catch (e) { window.location.hash = ""; }
      }
    }

    function parseModuleHref(href) {
      if (!href) return null;
      var m = href.match(/(?:^|\/)modules\/([^\/#]+)\.html(?:#(.*))?$/);
      if (m) return { slug: m[1], anchor: m[2] || "" };
      var m2 = href.match(/^([^\/#]+)\.html(?:#(.*))?$/);
      if (m2 && m2[1] !== "index") return { slug: m2[1], anchor: m2[2] || "" };
      return null;
    }

    function navigateShellUrl(href, scrollNav) {
      var parsed = parseModuleHref(href);
      if (parsed) {
        openInFrame(parsed.slug, parsed.anchor, true, scrollNav);
        return true;
      }
      if (href && href.indexOf("index.html") !== -1) {
        showOverview(true);
        return true;
      }
      return false;
    }

    if (isShell && docFrame) {
      document.querySelectorAll(".nav-link, .module-card").forEach(function (a) {
        a.addEventListener("click", function (e) {
          if (e.ctrlKey || e.metaKey || e.shiftKey || e.button === 1) return;
          var slug = a.getAttribute("data-slug");
          if (slug) {
            e.preventDefault();
            openInFrame(slug, "", true, false);
          }
        });
      });

      var brandHome = document.getElementById("brand-home");
      if (brandHome) {
        brandHome.addEventListener("click", function (e) {
          if (e.ctrlKey || e.metaKey || e.shiftKey || e.button === 1) return;
          e.preventDefault();
          showOverview(true);
        });
      }

      docFrame.addEventListener("load", function () {
        var cur = null;
        try { cur = localStorage.getItem(THEME_KEY); } catch (e) {}
        try {
          docFrame.contentWindow.postMessage({ type: "tsl-theme", theme: cur || defaultTheme }, "*");
        } catch (e) {}
      });

      window.addEventListener("message", function (e) {
        var msg = e.data;
        if (!msg || typeof msg !== "object") return;
        if (msg.type === "tsl-open-search") {
          openSearch();
        } else if (msg.type === "tsl-overview") {
          showOverview(true);
        } else if (msg.type === "tsl-nav" && msg.slug) {
          openInFrame(msg.slug, msg.anchor || "", true, true);
        } else if (msg.type === "tsl-loaded" && msg.slug) {
          setActiveNav(msg.slug, false);
          var h = "#" + msg.slug + (msg.anchor ? "/" + msg.anchor : "");
          if (window.location.hash !== h) {
            try { history.replaceState(null, "", h); } catch (err) {}
          }
        }
      });

      function syncFromHash() {
        var raw = (window.location.hash || "").replace(/^#/, "");
        if (!raw) {
          showOverview(false);
          return;
        }
        var slash = raw.indexOf("/");
        var slug = slash === -1 ? raw : raw.slice(0, slash);
        var anchor = slash === -1 ? "" : raw.slice(slash + 1);
        openInFrame(slug, anchor, false, true);
      }
      window.addEventListener("hashchange", syncFromHash);
      syncFromHash();
    } else if (isEmbedded) {
      var mySlug = root.getAttribute("data-module-slug") || "";
      try {
        window.parent.postMessage({
          type: "tsl-loaded",
          slug: mySlug,
          anchor: (window.location.hash || "").replace(/^#/, "")
        }, "*");
      } catch (e) {}

      window.addEventListener("message", function (e) {
        var msg = e.data;
        if (msg && msg.type === "tsl-theme" && msg.theme) {
          applyTheme(msg.theme, false);
        }
      });

      document.addEventListener("click", function (e) {
        if (e.ctrlKey || e.metaKey || e.shiftKey || e.button === 1) return;
        var a = e.target.closest ? e.target.closest("a[href]") : null;
        if (!a) return;
        var href = a.getAttribute("href") || "";
        if (href.indexOf("index.html") !== -1) {
          e.preventDefault();
          window.parent.postMessage({ type: "tsl-overview" }, "*");
          return;
        }
        var parsed = parseModuleHref(href);
        if (parsed && parsed.slug !== mySlug) {
          e.preventDefault();
          window.parent.postMessage({ type: "tsl-nav", slug: parsed.slug, anchor: parsed.anchor }, "*");
        }
      });
    }

    // Kind filter pills on module pages
    document.querySelectorAll(".filter-pill").forEach(function (pill) {
      pill.addEventListener("click", function () {
        var kind = pill.getAttribute("data-kind");
        document.querySelectorAll(".filter-pill").forEach(function (p) {
          p.classList.toggle("active", p === pill);
        });
        document.querySelectorAll(".item-card").forEach(function (card) {
          var ck = card.getAttribute("data-kind");
          card.style.display = kind === "all" || ck === kind ? "" : "none";
        });
        document.querySelectorAll(".section-group").forEach(function (sec) {
          var sk = sec.getAttribute("data-kind");
          sec.style.display = kind === "all" || sk === kind ? "" : "none";
        });
      });
    });

    // Copy code buttons
    document.querySelectorAll("[data-copy]").forEach(function (btn) {
      btn.addEventListener("click", function () {
        var pre = btn.closest(".code-block").querySelector("pre");
        if (!pre) return;
        var text = pre.textContent || "";
        if (navigator.clipboard && navigator.clipboard.writeText) {
          navigator.clipboard.writeText(text).then(function () {
            btn.textContent = "Copied!";
            setTimeout(function () { btn.textContent = "Copy"; }, 1400);
          });
        }
      });
    });

    // Scroll spy for right TOC
    var tocLinks = Array.prototype.slice.call(document.querySelectorAll(".toc-link"));
    if (tocLinks.length > 0) {
      var targets = tocLinks
        .map(function (a) {
          var id = (a.getAttribute("href") || "").replace(/^#/, "");
          return { link: a, el: document.getElementById(id) };
        })
        .filter(function (x) { return !!x.el; });

      function updateToc() {
        var y = window.scrollY + 110;
        var current = targets[0];
        for (var i = 0; i < targets.length; i++) {
          if (targets[i].el.offsetTop <= y) current = targets[i];
        }
        targets.forEach(function (t) {
          t.link.classList.toggle("active", t === current);
        });
      }
      window.addEventListener("scroll", updateToc, { passive: true });
      updateToc();
    }

    // Instant Search Modal (Ctrl+K / Cmd+K / '/')
    var backdrop = document.getElementById("search-backdrop");
    var input = document.getElementById("search-input");
    var resultsEl = document.getElementById("search-results");
    var trigger = document.getElementById("search-trigger");
    var prefix = root.getAttribute("data-root-prefix") || "";
    var selectedIdx = 0;
    var rendered = [];

    function openSearch() {
      if (!backdrop) return;
      backdrop.classList.add("open");
      if (input) {
        input.value = "";
        input.focus();
        renderResults("");
      }
    }
    function closeSearch() {
      if (backdrop) backdrop.classList.remove("open");
    }

    if (trigger) trigger.addEventListener("click", openSearch);
    if (backdrop) {
      backdrop.addEventListener("click", function (e) {
        if (e.target === backdrop) closeSearch();
      });
    }

    document.addEventListener("keydown", function (e) {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        if (isEmbedded) {
          window.parent.postMessage({ type: "tsl-open-search" }, "*");
        } else {
          openSearch();
        }
      } else if (e.key === "/" && document.activeElement.tagName !== "INPUT" && document.activeElement.tagName !== "TEXTAREA") {
        e.preventDefault();
        if (isEmbedded) {
          window.parent.postMessage({ type: "tsl-open-search" }, "*");
        } else {
          openSearch();
        }
      } else if (e.key === "Escape") {
        closeSearch();
      }
    });

    function scoreItem(item, q) {
      var name = item.n.toLowerCase();
      var mod = item.m.toLowerCase();
      var desc = (item.d || "").toLowerCase();
      if (name === q) return 100;
      if (name.indexOf(q) === 0) return 80;
      if (name.indexOf(q) !== -1) return 60;
      if ((mod + "." + name).indexOf(q) !== -1) return 45;
      if (mod.indexOf(q) !== -1) return 35;
      if (desc.indexOf(q) !== -1) return 20;
      return 0;
    }

    function esc(s) {
      return s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");
    }

    function renderResults(raw) {
      if (!resultsEl) return;
      var index = window.__TSL_SEARCH_INDEX__ || [];
      var q = raw.trim().toLowerCase();
      var matches;
      if (!q) {
        matches = index.filter(function (x) { return x.k === "module"; }).slice(0, 15);
      } else {
        matches = index
          .map(function (item) { return { item: item, s: scoreItem(item, q) }; })
          .filter(function (x) { return x.s > 0; })
          .sort(function (a, b) { return b.s - a.s || a.item.n.length - b.item.n.length; })
          .slice(0, 30)
          .map(function (x) { return x.item; });
      }
      rendered = matches;
      selectedIdx = 0;
      if (matches.length === 0) {
        resultsEl.innerHTML = '<div class="search-empty">No matching symbols found.</div>';
        return;
      }
      resultsEl.innerHTML = matches.map(function (it, idx) {
        var cls = "search-item" + (idx === 0 ? " selected" : "");
        var badgeCls = "badge badge-" + it.c;
        return '<a class="' + cls + '" href="' + esc(prefix + it.u) + '">' +
          '<div class="search-item-top"><span class="' + badgeCls + '">' + esc(it.k) + '</span>' +
          '<span>' + esc(it.n) + '</span>' +
          '<span class="search-item-mod">' + esc(it.m) + '</span></div>' +
          (it.d ? '<div class="search-item-desc">' + esc(it.d) + '</div>' : '') +
          '</a>';
      }).join("");
    }

    if (input) {
      input.addEventListener("input", function () { renderResults(input.value); });
      input.addEventListener("keydown", function (e) {
        if (e.key === "ArrowDown") {
          e.preventDefault();
          if (rendered.length > 0) {
            selectedIdx = (selectedIdx + 1) % rendered.length;
            highlightSelected();
          }
        } else if (e.key === "ArrowUp") {
          e.preventDefault();
          if (rendered.length > 0) {
            selectedIdx = (selectedIdx - 1 + rendered.length) % rendered.length;
            highlightSelected();
          }
        } else if (e.key === "Enter") {
          var cur = resultsEl.querySelectorAll(".search-item")[selectedIdx];
          if (cur) {
            e.preventDefault();
            var href = cur.getAttribute("href");
            if (!isShell || !navigateShellUrl(href, true)) {
              window.location.href = href;
            }
            closeSearch();
          }
        }
      });
    }

    if (resultsEl && isShell) {
      resultsEl.addEventListener("click", function (e) {
        var a = e.target.closest ? e.target.closest("a.search-item") : null;
        if (!a) return;
        e.preventDefault();
        navigateShellUrl(a.getAttribute("href"), true);
        closeSearch();
      });
    }

    function highlightSelected() {
      var nodes = resultsEl.querySelectorAll(".search-item");
      nodes.forEach(function (n, idx) {
        n.classList.toggle("selected", idx === selectedIdx);
        if (idx === selectedIdx) n.scrollIntoView({ block: "nearest" });
      });
    }
  });
})();
"##;
