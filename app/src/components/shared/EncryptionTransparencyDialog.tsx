import { lazy, Suspense, useLayoutEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { AlertTriangle, KeyRound, ShieldCheck, X } from 'lucide-react';
import type { EncryptionState } from '../../types';
import { useEncryption } from '../../hooks/useEncryption';
import { useModalFocus } from '../../hooks/useModalFocus';

const OfflineFileRecovery = lazy(() => import('./OfflineFileRecovery'));

function SignedInRecovery({ onClose }: { onClose: () => void }) {
  const { vaultRevision } = useEncryption();
  const initialRevision = useRef(vaultRevision);
  const changed = initialRevision.current !== vaultRevision;
  useLayoutEffect(() => { if (changed) onClose(); }, [changed, onClose]);
  return changed ? null : <Suspense fallback={null}><OfflineFileRecovery onClose={onClose} /></Suspense>;
}

const statusKeys: Record<EncryptionState, string> = {
  plain: 'workspace.protection_plain',
  encrypted_locked: 'protection_copy.locked',
  encrypted_key_missing: 'protection_copy.locked',
  encrypted_unlocked: 'protection_copy.unlocked',
  encrypted_corrupt: 'protection_copy.corrupt',
  encrypted_metadata_invalid: 'recovery263.metadata',
  encrypted_verifying: 'recovery263.pending',
  encrypted_unsupported_version: 'protection_labels.newer_version',
};

interface EncryptionTransparencyDialogProps {
  onClose: () => void;
  state?: EncryptionState;
  onOpenLibrary?: () => void;
}

export function EncryptionTransparencyDialog({ onClose, state, onOpenLibrary }: EncryptionTransparencyDialogProps) {
  const { t } = useTranslation();
  const panelRef = useRef<HTMLDivElement>(null);
  const [offline, setOffline] = useState(false);
  useModalFocus(panelRef, onClose);
  const needsRecovery = state && state !== 'plain' && state !== 'encrypted_unlocked';
  return (
    // Portal events still bubble through the file row. Keep dialog gestures local.
    <div onClick={event => event.stopPropagation()} onDoubleClick={event => event.stopPropagation()}
      onPointerDown={event => event.stopPropagation()} onContextMenu={event => event.stopPropagation()}>
      <div className="fixed inset-0 z-[290] flex items-center justify-center bg-app-overlay p-4 backdrop-blur-sm" onMouseDown={onClose}>
        <div ref={panelRef} role="dialog" aria-modal="true" aria-labelledby="protection-info-title" tabIndex={-1}
          className="quiet-raised max-h-[90vh] w-[min(520px,calc(100vw-2rem))] overflow-y-auto" onMouseDown={event => event.stopPropagation()}>
          <header className="flex items-center justify-between border-b border-app-border-subtle px-5 py-4">
            <h2 id="protection-info-title" className="flex items-center gap-2 text-base font-semibold text-app-text">
              <ShieldCheck className="h-5 w-5 text-app-accent" />{state ? t('protection_copy.why') : t('protection_copy.how')}
            </h2>
            <button type="button" onClick={onClose} className="quiet-control p-2 text-app-text-secondary" aria-label={t('protection_copy.close')}><X className="h-4 w-4" /></button>
          </header>
          <div className="space-y-4 p-5 text-sm leading-6 text-app-text-secondary">
            {state && <div className="rounded-lg border border-app-border-subtle bg-app-surface-sunken/30 p-3">
              <strong className="text-app-text">{t('protection_copy.current')}</strong> {t(statusKeys[state])}
              {state === 'encrypted_key_missing' && <p>{t('recovery263.vaultMismatch')}</p>}
            </div>}
            {needsRecovery && onOpenLibrary && <div className="space-y-2">
              <p>{t('recovery263.credentialHelp')}</p>
              <p>
                <button type="button" className="quiet-control px-3 py-2 text-app-accent" onClick={() => { onClose(); onOpenLibrary(); }}>{t('workspace.title')}</button>
                {' → '}{t('workspace.prepare_offline')}{' → '}{t('file_export.export')}
              </p>
              <button type="button" className="quiet-control px-3 py-2 text-app-accent" onClick={() => setOffline(true)}>{t('common.offline_files')}</button>
            </div>}
            <div className="flex gap-3"><KeyRound className="mt-1 h-4 w-4 shrink-0 text-app-accent" /><p>{t('protection_copy.before_upload')}</p></div>
            <div className="flex gap-3"><ShieldCheck className="mt-1 h-4 w-4 shrink-0 text-app-success" /><p>{t('protection_copy.integrity')}</p></div>
            <div className="flex gap-3 rounded-lg border border-app-warning/20 bg-app-warning/5 p-3">
              <AlertTriangle className="mt-1 h-4 w-4 shrink-0 text-app-warning" />
              <p><strong className="text-app-text">{t('protection_copy.limitations')}</strong> {t('protection_copy.recovery_warning')}</p>
            </div>
          </div>
          <footer className="flex justify-end border-t border-app-border-subtle px-5 py-4">
            <button type="button" onClick={onClose} className="quiet-control bg-app-accent px-4 py-2 text-sm font-semibold text-app-accent-contrast">{t('ui_copy.understood')}</button>
          </footer>
        </div>
      </div>
      {offline && <SignedInRecovery onClose={() => setOffline(false)} />}
    </div>
  );
}
