export type FileCategory =
  | 'video'
  | 'disk_image'
  | 'archive'
  | 'build_artifact'
  | 'image'
  | 'audio'
  | 'application'
  | 'document'
  | 'system_cache'
  | 'other';

export type NodeKind = 'file' | 'directory' | 'symlink' | 'other';
export type SizeMetric = 'disk' | 'logical';
export type SortField = 'disk_size' | 'logical_size' | 'name' | 'modified' | 'file_count';
export type GroupBy = 'category' | 'extension' | 'size_tier' | 'age';

export interface VolumeInfo {
  name: string;
  mount_point: string;
  fs_type: string;
  total_bytes: number;
  available_bytes: number;
  used_bytes: number;
  is_removable: boolean;
}

export interface QuickTarget {
  label: string;
  path: string;
  kind: string;
}

export interface VolumesPayload {
  volumes: VolumeInfo[];
  quick_targets: QuickTarget[];
}

export interface ScanProgress {
  files_scanned: number;
  dirs_scanned: number;
  total_disk_bytes: number;
  total_logical_bytes: number;
  warnings_count: number;
  elapsed_ms: number;
  current_path: string;
  done: boolean;
  cancelled: boolean;
  backend_used?: string;
}

export interface ScanSummary {
  root_id: number;
  root_path: string;
  root_name: string;
  total_disk_bytes: number;
  total_logical_bytes: number;
  total_files: number;
  total_nodes: number;
  warnings_count: number;
  scan_duration_ms: number;
}

export interface McpClientStatus {
  key: string;
  name: string;
  is_configured: boolean;
  config_path?: string;
}

export interface McpHttpStatus {
  running: boolean;
  url?: string;
  token?: string;
  port: number;
  read_only: boolean;
}

export interface DuplicateFileEntry {
  id: number;
  name: string;
  path: string;
  disk_size: number;
  logical_size: number;
  modified_ts: number;
}

export interface DuplicateGroup {
  hash: string;
  size_bytes: number;
  wasted_bytes: number;
  files: DuplicateFileEntry[];
}

export interface DuplicateReport {
  total_groups: number;
  total_duplicate_files: number;
  total_wasted_bytes: number;
  groups: DuplicateGroup[];
}

export interface DevCacheEntry {
  name: string;
  category: string;
  path: string;
  disk_size: number;
  file_count: number;
  cleanup_hint: string;
}

export interface DevCachesReport {
  total_bytes: number;
  caches: DevCacheEntry[];
}

export interface SnapshotSummary {
  id: string;
  label?: string;
  root_path: string;
  created_at_epoch_ms: number;
  total_disk_bytes: number;
  total_logical_bytes: number;
  total_files: number;
  entries_count: number;
}

export interface DirDelta {
  rel_path: string;
  old_disk_bytes: number;
  new_disk_bytes: number;
  delta_disk_bytes: number;
  old_files: number;
  new_files: number;
  delta_files: number;
}

export interface SnapshotDiff {
  from_id: string;
  to_id: string;
  root_path: string;
  elapsed_seconds: number;
  old_disk_bytes: number;
  new_disk_bytes: number;
  delta_disk_bytes: number;
  delta_logical_bytes: number;
  delta_files: number;
  top_grown: DirDelta[];
  top_shrunk: DirDelta[];
  newly_added: DirDelta[];
  removed: DirDelta[];
}

export interface ArchiveResult {
  source_path: string;
  archive_path: string;
  original_bytes: number;
  archived_bytes: number;
  saved_bytes: number;
  compression_ratio: number;
  trashed_original: boolean;
}

export type RiskTier = 'safe' | 'review' | 'caution';

export interface CleanupRecommendation {
  id: number;
  name: string;
  path: string;
  kind: NodeKind;
  tier: RiskTier;
  reason: string;
  reclaimable_bytes: number;
  file_count: number;
}

export interface CleanupPlan {
  total_reclaimable_bytes: number;
  safe_bytes: number;
  review_bytes: number;
  caution_bytes: number;
  total_items: number;
  items: CleanupRecommendation[];
}

export interface StorageHealthScore {
  score: number;
  grade: string;
  root_path: string;
  total_disk_bytes: number;
  total_files: number;
  bloat_bytes: number;
  bloat_percent: number;
  empty_dirs_count: number;
  warnings_count: number;
  volume_free_percent?: number;
  highlights: string[];
}

export interface NodeItem {
  id: number;
  parent: number;
  name: string;
  path: string;
  ext: string;
  kind: NodeKind;
  category: FileCategory;
  disk_size: number;
  logical_size: number;
  file_count: number;
  modified_ts: number;
  percent_of_parent: number;
  is_bloat: boolean;
  is_hardlink_dup: boolean;
  is_cloud_dataless: boolean;
  has_perm_err: boolean;
  bloat_reason: string | null;
}

export interface PagedNodes {
  total: number;
  items: NodeItem[];
}

export interface BreadcrumbItem {
  id: number;
  name: string;
}

export interface GroupEntry {
  key: string;
  label: string;
  category: FileCategory | null;
  disk_size: number;
  logical_size: number;
  file_count: number;
  percent: number;
}

export interface ScanWarning {
  path: string;
  message: string;
}

export interface DeleteResult {
  deleted_count: number;
  reclaimed_disk_bytes: number;
  reclaimed_logical_bytes: number;
  errors: string[];
}

export interface TreemapRect {
  x: number;
  y: number;
  w: number;
  h: number;
  nodeId: number;
  size: number;
  categoryIndex: number;
  depth: number;
  kindIndex: number;
  flags: number;
}

export interface AgeBucket {
  label: string;
  min_days: number;
  max_days: number | null;
  file_count: number;
  logical_bytes: number;
  disk_bytes: number;
  percent: number;
}

export interface SizeBucket {
  label: string;
  min_bytes: number;
  max_bytes: number | null;
  file_count: number;
  logical_bytes: number;
  disk_bytes: number;
  slack_bytes: number;
  percent: number;
}

export interface ExtensionStat {
  extension: string;
  file_count: number;
  logical_bytes: number;
  disk_bytes: number;
  percent: number;
}

export interface StorageAnalytics {
  root_path: string;
  metric: SizeMetric;
  total_files: number;
  total_dirs: number;
  total_logical_bytes: number;
  total_disk_bytes: number;
  total_slack_bytes: number;
  slack_percent: number;
  age_buckets: AgeBucket[];
  size_buckets: SizeBucket[];
  top_extensions: ExtensionStat[];
}
