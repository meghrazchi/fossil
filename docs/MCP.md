# Fossil MCP Server - AI Assistant Integration Guide

Fossil includes a built-in **Model Context Protocol (MCP)** server that allows AI assistants like **Claude Desktop**, **Claude Code**, **Gemini CLI**, **Google Antigravity**, **OpenAI Codex CLI**, and **ChatGPT (Web & Desktop)** to inspect storage, search across files, identify build bloat, and safely manage files on your machine.

---

## Quick Setup by Assistant

### 1. Claude Desktop & Claude Code

#### 1-Click CLI Setup

```bash
# Configure Claude Desktop
fossil mcp install claude-desktop

# Configure Claude Code
fossil mcp install claude-code
```

#### Manual Claude Desktop Configuration

Add Fossil to your `claude_desktop_config.json`:

- **macOS:** `~/Library/Application Support/Claude/claude_desktop_config.json`
- **Windows:** `%APPDATA%\Claude\claude_desktop_config.json`
- **Linux:** `~/.config/Claude/claude_desktop_config.json`

```json
{
  "mcpServers": {
    "fossil": {
      "command": "/absolute/path/to/fossil",
      "args": ["mcp"]
    }
  }
}
```

---

### 2. Gemini CLI & Google Antigravity

#### 1-Click CLI Setup

```bash
# Configure Gemini CLI
fossil mcp install gemini

# Configure Google Antigravity
fossil mcp install antigravity
```

#### Manual Gemini Configuration

Add to `~/.gemini/settings.json` (or `~/.gemini/antigravity/settings.json`):

```json
{
  "mcpServers": {
    "fossil": {
      "command": "/absolute/path/to/fossil",
      "args": ["mcp"]
    }
  }
}
```

---

### 3. ChatGPT (Web & Desktop)

ChatGPT connects to MCP servers over **Streamable HTTP** (`POST /mcp` with Bearer Token authentication).

#### Step 1: Start the Fossil HTTP MCP Server

```bash
fossil mcp serve --http --addr 127.0.0.1:7742
```

Fossil will print a secure random authentication token, for example:

```text
Fossil MCP HTTP server listening on http://127.0.0.1:7742
Authentication token: a1b2c3d4e5f6...
MCP Endpoint: http://127.0.0.1:7742/mcp
```

#### Step 2: Expose Secure Tunnel (for ChatGPT Web)

Because ChatGPT Web runs in the cloud, expose your local port securely using Cloudflare Tunnel or Tailscale Funnel:

```bash
# Using Cloudflare Tunnel
cloudflared tunnel --url http://127.0.0.1:7742

# Or using Tailscale Funnel
tailscale funnel 7742
```

#### Step 3: Configure in ChatGPT

1. Go to **ChatGPT Settings** &rarr; **Connected apps** / **MCP Connectors**.
2. Add a new MCP server:
   - **URL:** `https://<your-tunnel-domain>/mcp` (or `http://127.0.0.1:7742/mcp` for local desktop app)
   - **Authentication:** Bearer Token
   - **Token:** Paste the token printed in Step 1.

Fossil also provides RFC 9728 OAuth 2.1 metadata discovery at `/.well-known/oauth-protected-resource`.

---

### 4. OpenAI Codex CLI

```bash
fossil mcp install codex
```

Or manually add to `~/.codex/config.toml`:

```toml
[mcp_servers.fossil]
command = "/absolute/path/to/fossil"
args = ["mcp"]
```

---

### 5. Cursor & VS Code

```bash
fossil mcp install cursor
# or
fossil mcp install vscode
```

Or manually configure `~/.cursor/mcp.json` or `.vscode/mcp.json`:

```json
{
  "mcpServers": {
    "fossil": {
      "command": "fossil",
      "args": ["mcp"]
    }
  }
}
```

---

## Verifying Setup

Check which AI clients are configured:

```bash
fossil mcp status
```

To remove Fossil from any assistant:

```bash
fossil mcp uninstall <client>
```

---

## Available MCP Tools

All Fossil MCP tools provide **Tool Annotations** (`readOnlyHint`, `destructiveHint`, `openWorldHint`) for safe execution and client confirmation prompts:

| Tool                           | Annotations             | Description                                                                                                        |
| :----------------------------- | :---------------------- | :----------------------------------------------------------------------------------------------------------------- |
| **`scan_directory`**           | `readOnlyHint: true`    | Scans a directory across all CPU cores and caches the arena in memory for instant queries.                         |
| **`list_children`**            | `readOnlyHint: true`    | Lists child entries of a folder directly from memory with sorting and pagination, with no rescan.                  |
| **`search_files`**             | `readOnlyHint: true`    | Case-insensitive multi-core search by name, path, extension, category, or file size.                               |
| **`get_largest_files`**        | `readOnlyHint: true`    | Returns the largest files sorted descending, with category and minimum age filters.                                |
| **`get_group_summary`**        | `readOnlyHint: true`    | Groups storage by `category`, `extension`, `size_tier`, or `age`.                                                  |
| **`get_bloat_dirs`**           | `readOnlyHint: true`    | Finds regeneratable build/cache directories (`node_modules`, `target`, `.venv`, `DerivedData`).                    |
| **`list_volumes`**             | `readOnlyHint: true`    | Lists mounted disks, filesystems, and common user target folders with usage stats.                                 |
| **`get_cache_status`**         | `readOnlyHint: true`    | Returns cached root path, total files/nodes, scan duration, and memory metrics.                                    |
| **`get_directory_tree`**       | `readOnlyHint: true`    | Returns a depth-limited, size-pruned tree of the heaviest branches in a single call.                               |
| **`get_path_details`**         | `readOnlyHint: true`    | Inspects detailed metadata for a path (disk vs. logical size, category, bloat reason, flags, breadcrumbs).         |
| **`get_scan_warnings`**        | `readOnlyHint: true`    | Lists permission-denied or skipped paths from the last scan so you know if totals may be incomplete.               |
| **`clear_cache`**              | `readOnlyHint: true`    | Clears the in-memory cached scan arena to release RAM.                                                             |
| **`find_duplicate_files`**     | `readOnlyHint: true`    | Finds exact duplicate files using parallel size-bucketing + BLAKE3 hashing, sorted by wasted bytes.                |
| **`get_dev_caches_summary`**   | `readOnlyHint: true`    | Audits global developer & local AI caches (Xcode, Docker, Homebrew, Cargo, npm/pnpm, pip/uv, Ollama, HF).          |
| **`find_stale_projects`**      | `readOnlyHint: true`    | Finds regeneratable bloat dirs (`node_modules`, `target`, `.venv`) in projects untouched for >= N days.            |
| **`find_cloud_placeholders`**  | `readOnlyHint: true`    | Lists cloud-only offloaded placeholder files (iCloud/OneDrive stubs taking 0 local disk bytes).                    |
| **`save_snapshot`**            | `readOnlyHint: false`   | Saves a lightweight directory-size snapshot of the scanned directory to track growth over time.                    |
| **`list_snapshots`**           | `readOnlyHint: true`    | Lists saved storage snapshots sorted newest-first, optionally filtered by root path.                               |
| **`diff_snapshots`**           | `readOnlyHint: true`    | Compares two snapshots (or a snapshot vs. live scan) to pinpoint which directories grew or shrank.                 |
| **`archive_path`**             | `destructiveHint: true` | Compresses a file or directory into `.tar.gz` with optional verified Trash of the original and `dry_run`.          |
| **`render_treemap_svg`**       | `readOnlyHint: true`    | Renders a self-contained dark-mode SVG treemap of the current or specified directory.                              |
| **`generate_cleanup_plan`**    | `readOnlyHint: true`    | Generates a deduplicated 3-tier (`safe`, `review`, `caution`) cleanup plan with exact reclaimable bytes.           |
| **`find_largest_dirs`**        | `readOnlyHint: true`    | Finds directories with the largest direct file size or highest direct file count (spots log/cache floods).         |
| **`find_empty_dirs`**          | `readOnlyHint: true`    | Lists empty directories (0 files) under the scanned path for safe cleanup.                                         |
| **`find_broken_symlinks`**     | `readOnlyHint: true`    | Lists dangling symlinks whose target paths no longer exist on disk.                                                |
| **`get_storage_health_score`** | `readOnlyHint: true`    | Computes a 0–100 storage health score, grade (A–F), bloat ratio, volume pressure, and action highlights.           |
| **`export_html_report`**       | `readOnlyHint: false`   | Generates and writes a self-contained offline HTML storage audit report (with embedded SVG treemap) to disk.       |
| **`get_storage_analytics`**    | `readOnlyHint: true`    | Computes file age distribution, size distribution with cluster slack overhead, and top file extensions.            |
| **`check_storage_budget`**     | `readOnlyHint: true`    | Evaluates storage budget rules (max total/bloat/file size, min health score, min free %, or `.fossilbudget.toml`). |
| **`export_csv_report`**        | `readOnlyHint: false`   | Exports top largest files to an RFC-4180 CSV spreadsheet for Excel, Sheets, or DuckDB analysis.                    |
| **`trash_paths`**              | `destructiveHint: true` | Safely moves files or directories to the OS Trash (protected system paths blocked). Supports `dry_run: true`.      |
| **`reveal_in_file_manager`**   | `readOnlyHint: true`    | Highlights a file or folder in Finder, File Explorer, or Linux file manager.                                       |

---

## MCP Prompts

Fossil exports ready-to-use guided workflows to compatible assistants:

- **`audit-disk-space`**: Complete disk audit discovering top space hogs, category distribution, and reclaimable storage.
- **`clean-dev-bloat`**: Discovers regeneratable development caches (`node_modules`, `target`, `.venv`, `DerivedData`) with safe dry-run preview.
- **`find-old-large-files`**: Spotlight large untouched files (videos, archives, disk images) not modified for N days.
- **`smart-cleanup-plan`**: Risk-tiered (`safe`, `review`, `caution`) cleanup plan with safe dry-run Trash confirmation.
- **`storage-deep-dive`**: Comprehensive storage audit combining health score, age/size/extension analytics, budget check, and cleanup plan.

---

## MCP Resources

- **`fossil://volumes`**: Live JSON representation of mounted storage drives and user quick targets.
- **`fossil://cache/summary`**: Current in-memory cached scan summary.

---

## Security & Sandboxing Options

You can enforce strict safety policies on the MCP server:

```bash
# Run in read-only mode (disables trash_paths and reveal)
fossil mcp --read-only

# Restrict file operations to specific directory trees
fossil mcp --allow-dir ~/Projects --allow-dir ~/Downloads
```
