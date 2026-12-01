import { CheckCircle2, Circle, X } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { useModalFocus } from '../../../hooks/useModalFocus';
import type { DriveGuideAccountProgress } from '../../../types/settings';
import type { DriveGuideRecovery } from '../../../services/driveGuide';
import { useRef } from 'react';

interface FirstFileGuideProps {
    progress: DriveGuideAccountProgress;
    recovery?: DriveGuideRecovery;
    retryAt?: number;
    actionPending: boolean;
    onUpload: () => void;
    onDownload: () => void;
    onOpen: () => void;
    onDismiss: () => void;
    onHelp: () => void;
    onOpenProxySettings: () => void;
    onOpenEncryptionSettings: () => void;
    onOpenDeviceStorage: () => void;
    onReviewLibrary: () => void;
    onOpenTransfers: () => void;
}

export function FirstFileGuide({ progress, recovery, retryAt, actionPending, onUpload, onDownload, onOpen, onDismiss, onHelp,
    onOpenProxySettings, onOpenEncryptionSettings, onOpenDeviceStorage, onReviewLibrary, onOpenTransfers }: FirstFileGuideProps) {
    const { t } = useTranslation();
    const panelRef = useRef<HTMLDivElement>(null);
    useModalFocus(panelRef, onDismiss);

    const uploaded = Boolean(progress.uploadedFile);
    const completed = uploaded && progress.downloaded && progress.opened;
    const activeAction = !uploaded ? onUpload : !progress.downloaded ? onDownload : !progress.opened ? onOpen : onDismiss;
    const activeLabel = !uploaded ? t('common.upload_file') : !progress.downloaded ? t('transfer_copy.download_file') : !progress.opened ? t('files.open') : t('ui_copy.finish');
    const recoveryAction = recovery === 'network' ? { label: t('settings.tab_proxy'), run: onOpenProxySettings }
        : recovery === 'unlock' ? { label: t('settings.tab_encryption'), run: onOpenEncryptionSettings }
            : recovery === 'storage' ? { label: t('workspace.tabs.storage'), run: onOpenDeviceStorage }
                : recovery === 'interrupted' ? { label: t('workspace.title'), run: onReviewLibrary }
                    : recovery === 'source_missing' ? { label: t('common.upload_file'), run: onUpload }
                        : recovery === 'other' ? { label: t('common.transfers'), run: onOpenTransfers } : undefined;
    const steps = [
        { label: t('common.upload_file'), description: t('first_file_guide.upload_description'), complete: uploaded },
        { label: t('transfer_copy.download_file'), description: t('first_file_guide.download_description'), complete: progress.downloaded },
        { label: t('files.open'), description: t('first_file_guide.open_description'), complete: progress.opened },
    ];

    if (completed) return <div role="status" aria-live="polite" className="fixed bottom-4 end-4 z-[260] flex max-w-[min(440px,calc(100vw-2rem))] items-center gap-3 rounded-xl border border-app-accent/30 bg-app-surface-raised p-4 text-app-text shadow-xl">
        <CheckCircle2 className="h-5 w-5 shrink-0 text-app-accent" aria-hidden="true" />
        <p className="min-w-0 flex-1 text-sm leading-5">{t('first_file_guide.completed')}</p>
        <button type="button" onClick={onDismiss} className="quiet-control px-3 py-2 text-xs font-medium text-app-accent">{t('ui_copy.finish')}</button>
    </div>;

    return <div className="fixed inset-0 z-[190] flex items-center justify-center bg-app-overlay p-4 backdrop-blur-sm">
        <div ref={panelRef} role="dialog" aria-modal="true" aria-labelledby="first-file-guide-title" tabIndex={-1} className="quiet-raised w-[min(540px,calc(100vw-2rem))] overflow-hidden">
            <header className="flex items-start justify-between gap-4 border-b border-app-border-subtle px-5 py-4">
                <div>
                    <p className="text-xs font-semibold uppercase tracking-wider text-app-accent">{t('drive_intro.progress', { current: Math.min(steps.filter(step => step.complete).length + 1, steps.length), total: steps.length })}</p>
                    <h2 id="first-file-guide-title" className="mt-1 text-lg font-semibold text-app-text">{t('first_file_guide.title')}</h2>
                </div>
                <button type="button" onClick={onDismiss} className="quiet-control p-2 text-app-text-secondary" aria-label={t('common.close')}><X className="h-4 w-4" /></button>
            </header>
            <div className="space-y-4 p-5">
                <p className="text-sm leading-6 text-app-text-secondary">{t('first_file_guide.description')}</p>
                <ol className="space-y-3">
                    {steps.map((step, index) => <li key={step.label} className={`rounded-xl border p-3 ${step.complete ? 'border-app-accent/25 bg-app-selected/40' : index === steps.findIndex(item => !item.complete) ? 'border-app-accent/35 bg-app-surface' : 'border-app-border-subtle bg-app-surface/50'}`}>
                        <div className="flex items-start gap-3">
                            {step.complete ? <CheckCircle2 className="mt-0.5 h-4 w-4 shrink-0 text-app-accent" aria-label={t('common.done')} /> : <Circle className="mt-0.5 h-4 w-4 shrink-0 text-app-text-tertiary" aria-hidden="true" />}
                            <div><p className="text-sm font-medium text-app-text">{step.label}</p><p className="mt-1 text-xs leading-5 text-app-text-secondary">{step.description}</p></div>
                        </div>
                    </li>)}
                </ol>
                {completed && <p role="status" className="rounded-xl border border-app-accent/25 bg-app-selected/40 p-3 text-sm text-app-text">{t('first_file_guide.completed')}</p>}
                {recovery && <div role="note" className="space-y-2 rounded-xl border border-app-border bg-app-surface p-3 text-xs leading-5 text-app-text-secondary">
                    <p>{t(recovery === 'other' ? 'first_file_guide.failure' : `first_file_guide.recovery_${recovery}`)}</p>
                    {recovery === 'backoff' && retryAt && retryAt > Date.now() && <p>{t('activity.retry_at', { time: new Date(retryAt).toLocaleTimeString() })}</p>}
                    {recoveryAction && <button type="button" onClick={recoveryAction.run} disabled={actionPending} className="quiet-control min-h-9 px-3 text-xs font-medium text-app-accent">{recoveryAction.label}</button>}
                </div>}
            </div>
            <footer className="flex flex-wrap items-center justify-between gap-2 border-t border-app-border-subtle px-5 py-4">
                <div className="flex gap-2"><button type="button" onClick={onHelp} className="quiet-control px-3 py-2 text-xs font-medium text-app-text-secondary">{t('drive_intro.help')}</button><button type="button" onClick={onDismiss} className="quiet-control px-3 py-2 text-xs font-medium text-app-text-secondary">{t('first_file_guide.later')}</button></div>
                <button type="button" onClick={activeAction} disabled={actionPending} aria-busy={actionPending} className="quiet-control bg-app-accent px-4 py-2 text-sm font-semibold text-app-accent-contrast disabled:opacity-60">{actionPending ? t('common.loading') : activeLabel}</button>
            </footer>
        </div>
    </div>;
}
