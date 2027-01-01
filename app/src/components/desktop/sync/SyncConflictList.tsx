import { AlertTriangle, X } from 'lucide-react';
import { toast } from 'sonner';
import { useTranslation } from 'react-i18next';
import { useRef } from 'react';
import { createPortal } from 'react-dom';
import { conflictKey, useSync } from '../../../context/SyncContext';
import { useActionScope } from '../../../hooks/useActionScope';
import { useModalFocus } from '../../../hooks/useModalFocus';
import type { ConflictResolution } from '../../../types/sync';
import { userFacingError } from '../../../services/userFacingError';

export function SyncConflictList({ onClose, review }: { onClose: () => void; review: boolean }) {
  const { t } = useTranslation();
  const { ownerId, conflicts, resolveConflict, resolving } = useSync();
  const panel = useRef<HTMLDivElement>(null);
  const capture = useActionScope(ownerId);
  useModalFocus(panel, onClose, review);
  const resolve = async (pairId: number, path: string, resolution: ConflictResolution) => {
    const current = capture();
    if (!current() || !conflicts.data?.some(row => row.pairId === pairId && row.relativePath === path)) return;
    try { await resolveConflict(pairId, path, resolution); }
    catch (error) { if (current()) toast.error(userFacingError(error, t)); }
  };
  const list = (
    <div ref={panel} className={`${review ? 'w-full' : 'fixed inset-x-6 bottom-6 z-[180]'} mx-auto max-w-3xl overflow-hidden rounded-xl border border-amber-500/30 bg-app-surface shadow-2xl`}
      role={review ? 'dialog' : 'region'} aria-modal={review || undefined} aria-labelledby="sync-conflict-title">
      <div className="flex items-center justify-between border-b border-app-border px-4 py-3">
        <h2 id="sync-conflict-title" className="flex items-center gap-2 text-sm font-semibold text-app-text"><AlertTriangle className="h-4 w-4 text-app-warning" />{t('sync.conflict.title')}</h2>
        <button type="button" onClick={onClose} aria-label={t('common.close')} className="quiet-control p-1.5 text-app-text-secondary"><X className="h-4 w-4" /></button>
      </div>
      <div className="max-h-72 space-y-2 overflow-y-auto p-3">
        {conflicts.isError ? <button type="button" className="quiet-control p-2 text-app-accent" onClick={() => void conflicts.refetch()}>{t('common.retry')}</button>
          : conflicts.isLoading ? <p role="status">{t('common.loading')}</p>
          : !conflicts.data?.length && <p role="status">{t('v5Activity.resolved')}</p>}
        {!conflicts.isError && (conflicts.data ?? []).map((conflict) => (
          <div key={conflictKey(ownerId,conflict.pairId,conflict.relativePath)} className="quiet-surface flex flex-wrap items-center gap-3 p-3">
            <div className="min-w-0 flex-1"><p className="truncate text-sm text-app-text">{conflict.relativePath}</p><p className="truncate text-xs text-app-text-tertiary">{conflict.label ?? conflict.localPath}</p></div>
            <fieldset disabled={resolving.has(conflictKey(ownerId,conflict.pairId,conflict.relativePath))}
              className="flex flex-wrap gap-1.5 disabled:opacity-50">
              <button type="button" onClick={() => void resolve(conflict.pairId, conflict.relativePath, 'keep_local')} className="quiet-control border border-app-border px-2.5 py-1.5 text-xs text-app-text">{t('sync.conflict.keep_local')}</button>
              <button type="button" onClick={() => void resolve(conflict.pairId, conflict.relativePath, 'keep_remote')} className="quiet-control border border-app-border px-2.5 py-1.5 text-xs text-app-text">{t('sync.conflict.keep_remote')}</button>
              <button type="button" onClick={() => void resolve(conflict.pairId, conflict.relativePath, 'keep_both')} className="quiet-control bg-app-accent px-2.5 py-1.5 text-xs text-white">{t('sync.conflict.keep_both')}</button>
            </fieldset>
          </div>
        ))}
      </div>
    </div>
  );
  return review ? createPortal(<div className="fixed inset-0 z-[190] flex items-center bg-app-overlay p-6">{list}</div>, document.body) : list;
}
