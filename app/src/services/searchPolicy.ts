export type SearchTypeFacet = 'all' | 'image' | 'video' | 'audio' | 'document' | 'archive' | 'other';
export type SearchSizeFacet = 'any' | 'small' | 'medium' | 'large';
export type SearchDateFacet = 'any' | '7d' | '30d' | '1y';

const EXTENSIONS_BY_TYPE: Readonly<Record<Exclude<SearchTypeFacet, 'all' | 'other'>, readonly string[]>> = {
  image: ['jpg', 'jpeg', 'png', 'gif', 'webp', 'heic', 'heif', 'bmp', 'avif', 'svg'],
  video: ['mp4', 'mov', 'mkv', 'webm', 'avi', 'm4v'],
  audio: ['mp3', 'm4a', 'wav', 'flac', 'aac', 'ogg', 'opus'],
  document: ['pdf', 'doc', 'docx', 'xls', 'xlsx', 'ppt', 'pptx', 'txt', 'md', 'rtf', 'csv'],
  archive: ['zip', 'rar', '7z', 'tar', 'gz', 'bz2', 'xz'],
};

const SMALL_FILE_LIMIT_BYTES = 10 * 1024 * 1024;
const MEDIUM_FILE_LIMIT_BYTES = 100 * 1024 * 1024;
export const MILLISECONDS_PER_DAY = 86_400_000;

type FileKind = Exclude<SearchTypeFacet, 'all'>;
type FileDescriptor = { name: string; file_ext?: string; mime_type?: string };

const fileKinds = new Map<string, FileKind>();
for (const [kind, extensions] of Object.entries(EXTENSIONS_BY_TYPE)) {
  for (const extension of extensions) fileKinds.set(extension, kind as FileKind);
}

// Match native search. Prefer a recognizable filename over stale metadata
// after a rename, then use the stored extension and finally the MIME type.
export function fileTypeFacet(file: FileDescriptor): FileKind {
  const dot = file.name.lastIndexOf('.');
  const mime = file.mime_type?.trim().toLowerCase();
  const named = dot < 0 ? '' : file.name.slice(dot + 1).toLowerCase();
  const extension = fileKinds.has(named) ? named : file.file_ext?.toLowerCase() ?? '';
  if (extension === 'ogg' && mime?.startsWith('video/')) return 'video';
  const kind = fileKinds.get(extension);
  if (kind) return kind;
  if (mime?.startsWith('image/')) return 'image';
  if (mime?.startsWith('video/')) return 'video';
  if (mime?.startsWith('audio/')) return 'audio';
  return 'other';
}

export function isGalleryFile(file: FileDescriptor): boolean {
  const kind = fileTypeFacet(file);
  return kind === 'image' || kind === 'video';
}

export function isPlaybackFile(file: FileDescriptor): boolean {
  const kind = fileTypeFacet(file);
  return kind === 'audio' || kind === 'video';
}

export function matchesSizeFacet(size: number, facet: SearchSizeFacet): boolean {
  if (facet === 'small') return size < SMALL_FILE_LIMIT_BYTES;
  if (facet === 'medium') return size >= SMALL_FILE_LIMIT_BYTES && size < MEDIUM_FILE_LIMIT_BYTES;
  if (facet === 'large') return size >= MEDIUM_FILE_LIMIT_BYTES;
  return true;
}

export function dateFacetDays(facet: Exclude<SearchDateFacet, 'any'>): number {
  if (facet === '7d') return 7;
  if (facet === '30d') return 30;
  return 365;
}
