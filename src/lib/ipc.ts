import { Channel, invoke } from '@tauri-apps/api/core';
import type {
  BreadcrumbItem,
  DeleteResult,
  FileCategory,
  GroupBy,
  GroupEntry,
  NodeItem,
  PagedNodes,
  ScanProgress,
  ScanSummary,
  ScanWarning,
  SizeMetric,
  SortField,
  TreemapRect,
  VolumesPayload,
} from './types';

const RECT_STRIDE = 32;

export async function getVolumes(): Promise<VolumesPayload> {
  return invoke<VolumesPayload>('get_volumes');
}

export async function startScan(
  path: string,
  onProgress: (progress: ScanProgress) => void,
  options?: { sameFilesystem?: boolean; skipHidden?: boolean },
): Promise<ScanSummary> {
  const channel = new Channel<ScanProgress>();
  channel.onmessage = onProgress;
  return invoke<ScanSummary>('start_scan', {
    path,
    sameFilesystem: options?.sameFilesystem ?? true,
    skipHidden: options?.skipHidden ?? false,
    onProgress: channel,
  });
}

export async function cancelScan(): Promise<void> {
  return invoke<void>('cancel_scan');
}

/**
 * Decodes a 32-byte-stride binary treemap buffer regardless of whether Tauri v2
 * delivered it as an ArrayBuffer, Uint8Array/ArrayBufferView, or number[].
 */
export function decodeTreemapBinary(raw: unknown): TreemapRect[] {
  let view: DataView | null = null;

  if (raw instanceof ArrayBuffer) {
    if (raw.byteLength >= RECT_STRIDE) {
      view = new DataView(raw);
    }
  } else if (ArrayBuffer.isView(raw)) {
    if (raw.byteLength >= RECT_STRIDE) {
      view = new DataView(raw.buffer, raw.byteOffset, raw.byteLength);
    }
  } else if (Array.isArray(raw)) {
    if (raw.length >= RECT_STRIDE) {
      const bytes = new Uint8Array(raw);
      view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    }
  }

  if (!view) {
    return [];
  }

  const count = Math.floor(view.byteLength / RECT_STRIDE);
  const rects: TreemapRect[] = new Array(count);

  for (let i = 0; i < count; i++) {
    const o = i * RECT_STRIDE;
    const x = view.getFloat32(o, true);
    const y = view.getFloat32(o + 4, true);
    const w = view.getFloat32(o + 8, true);
    const h = view.getFloat32(o + 12, true);
    const nodeId = view.getUint32(o + 16, true);
    const sizeLo = view.getUint32(o + 20, true);
    const sizeHi = view.getUint32(o + 24, true);
    const size = sizeHi * 4294967296 + sizeLo;
    const categoryIndex = view.getUint8(o + 28);
    const depth = view.getUint8(o + 29);
    const kindIndex = view.getUint8(o + 30);
    const flags = view.getUint8(o + 31);

    rects[i] = { x, y, w, h, nodeId, size, categoryIndex, depth, kindIndex, flags };
  }

  return rects;
}

/**
 * Fetches binary squarified treemap layout directly from the backend and decodes it via DataView
 * with zero JSON parsing overhead.
 */
export async function getTreemapLayout(
  rootId: number,
  width: number,
  height: number,
  metric: SizeMetric,
  categoryFilter: FileCategory | null,
  maxDepth = 3,
): Promise<TreemapRect[]> {
  const raw = await invoke<unknown>('get_treemap_layout', {
    rootId,
    width,
    height,
    metric,
    categoryFilter,
    maxDepth,
  });

  return decodeTreemapBinary(raw);
}

export async function getNodeDetails(nodeId: number, metric: SizeMetric): Promise<NodeItem> {
  return invoke<NodeItem>('get_node_details', { nodeId, metric });
}

export async function getNodeNames(nodeIds: number[]): Promise<string[]> {
  if (nodeIds.length === 0) return [];
  return invoke<string[]>('get_node_names', { nodeIds });
}

export async function getBreadcrumbs(nodeId: number): Promise<BreadcrumbItem[]> {
  return invoke<BreadcrumbItem[]>('get_breadcrumbs', { nodeId });
}

export async function getChildren(params: {
  parentId: number;
  metric: SizeMetric;
  sortBy: SortField;
  descending: boolean;
  categoryFilter: FileCategory | null;
  search: string;
  offset: number;
  limit: number;
}): Promise<PagedNodes> {
  return invoke<PagedNodes>('get_children', {
    parentId: params.parentId,
    metric: params.metric,
    sortBy: params.sortBy,
    descending: params.descending,
    categoryFilter: params.categoryFilter,
    search: params.search || null,
    offset: params.offset,
    limit: params.limit,
  });
}

export async function getLargestFiles(params: {
  rootId: number;
  metric: SizeMetric;
  categoryFilter: FileCategory | null;
  extFilter: string | null;
  search: string;
  minAgeDays: number | null;
  offset: number;
  limit: number;
}): Promise<PagedNodes> {
  return invoke<PagedNodes>('get_largest_files', {
    rootId: params.rootId,
    metric: params.metric,
    categoryFilter: params.categoryFilter,
    extFilter: params.extFilter,
    search: params.search || null,
    minAgeDays: params.minAgeDays,
    offset: params.offset,
    limit: params.limit,
  });
}

export async function getGroupSummary(
  rootId: number,
  groupBy: GroupBy,
  metric: SizeMetric,
): Promise<GroupEntry[]> {
  return invoke<GroupEntry[]>('get_group_summary', { rootId, groupBy, metric });
}

export async function getBloatDirs(
  rootId: number,
  metric: SizeMetric,
  limit = 100,
): Promise<NodeItem[]> {
  return invoke<NodeItem[]>('get_bloat_dirs', { rootId, metric, limit });
}

export async function getScanWarnings(offset = 0, limit = 200): Promise<ScanWarning[]> {
  return invoke<ScanWarning[]>('get_scan_warnings', { offset, limit });
}

export async function revealInFileManager(nodeId: number): Promise<void> {
  return invoke<void>('reveal_in_file_manager', { nodeId });
}

export async function trashNodes(nodeIds: number[]): Promise<DeleteResult> {
  return invoke<DeleteResult>('trash_nodes', { nodeIds });
}

export async function deleteNodesPermanently(nodeIds: number[]): Promise<DeleteResult> {
  return invoke<DeleteResult>('delete_nodes_permanently', { nodeIds });
}

export async function getMcpClientStatuses(): Promise<import('./types').McpClientStatus[]> {
  return invoke<import('./types').McpClientStatus[]>('get_mcp_client_statuses');
}

export async function installMcpClient(client: string): Promise<string> {
  return invoke<string>('install_mcp_client', { client });
}

export async function uninstallMcpClient(client: string): Promise<string> {
  return invoke<string>('uninstall_mcp_client', { client });
}

export async function getAppVersion(): Promise<string> {
  return invoke<string>('get_app_version');
}

export async function getMcpHttpStatus(): Promise<import('./types').McpHttpStatus> {
  return invoke<import('./types').McpHttpStatus>('get_mcp_http_status');
}

export async function startMcpHttpServer(
  port?: number,
  readOnly?: boolean,
): Promise<import('./types').McpHttpStatus> {
  return invoke<import('./types').McpHttpStatus>('start_mcp_http_server', {
    port,
    readOnly,
  });
}

export async function stopMcpHttpServer(): Promise<import('./types').McpHttpStatus> {
  return invoke<import('./types').McpHttpStatus>('stop_mcp_http_server');
}

export async function findDuplicateFiles(
  rootId: number,
  minSize = 1_048_576,
  limit = 50,
): Promise<import('./types').DuplicateReport> {
  return invoke<import('./types').DuplicateReport>('find_duplicate_files', {
    rootId,
    minSize,
    limit,
  });
}

export async function getDevCaches(): Promise<import('./types').DevCachesReport> {
  return invoke<import('./types').DevCachesReport>('get_dev_caches');
}

export async function saveSnapshot(label?: string): Promise<import('./types').SnapshotSummary> {
  return invoke<import('./types').SnapshotSummary>('save_snapshot', { label });
}

export async function listSnapshots(
  rootPath?: string,
): Promise<import('./types').SnapshotSummary[]> {
  return invoke<import('./types').SnapshotSummary[]>('list_snapshots', { rootPath });
}

export async function diffSnapshotWithCurrent(
  fromSnapshotId: string,
  limit = 25,
): Promise<import('./types').SnapshotDiff> {
  return invoke<import('./types').SnapshotDiff>('diff_snapshot_with_current', {
    fromSnapshotId,
    limit,
  });
}

export async function archiveNode(
  nodeId: number,
  trashOriginal = false,
): Promise<import('./types').ArchiveResult> {
  return invoke<import('./types').ArchiveResult>('archive_node', {
    nodeId,
    trashOriginal,
  });
}

export async function exportTreemapSvg(
  rootId: number,
  metric: SizeMetric,
  outputPath: string,
): Promise<string> {
  return invoke<string>('export_treemap_svg', {
    rootId,
    metric,
    outputPath,
  });
}

export async function generateCleanupPlan(
  rootId: number,
  metric: SizeMetric,
  staleProjectDays = 60,
): Promise<import('./types').CleanupPlan> {
  return invoke<import('./types').CleanupPlan>('generate_cleanup_plan', {
    rootId,
    metric,
    staleProjectDays,
  });
}

export async function getStorageHealthScore(
  rootId: number,
  metric: SizeMetric,
): Promise<import('./types').StorageHealthScore> {
  return invoke<import('./types').StorageHealthScore>('get_storage_health_score', {
    rootId,
    metric,
  });
}

export async function exportHtmlReport(
  rootId: number,
  metric: SizeMetric,
  outputPath: string,
): Promise<string> {
  return invoke<string>('export_html_report', {
    rootId,
    metric,
    outputPath,
  });
}

export async function getStorageAnalytics(
  rootId: number,
  metric: SizeMetric,
  topExtensions = 20,
): Promise<import('./types').StorageAnalytics> {
  return invoke<import('./types').StorageAnalytics>('get_storage_analytics', {
    rootId,
    metric,
    topExtensions,
  });
}

export async function exportCsvReport(
  rootId: number,
  metric: SizeMetric,
  outputPath: string,
  limit = 1000,
): Promise<string> {
  return invoke<string>('export_csv_report', {
    rootId,
    metric,
    outputPath,
    limit,
  });
}
