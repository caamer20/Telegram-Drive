import { advanced, focusSetting } from './settings/settingsTargets';
import { HelpTip } from './HelpTip';
import { lazy, Suspense, useState, useEffect, useRef } from 'react';
import { motion, AnimatePresence } from 'framer-motion';
import { X, RotateCcw, Globe, Key, Check, Shield, Gauge, Link, Info, Palette, Search, Bug, FolderSync } from 'lucide-react';
import { invoke } from '@tauri-apps/api/core';
import { toast } from 'sonner';
import { useSupporter } from '../../../context/SupporterContext';
import { useSettings } from '../../../context/SettingsContext';
import { useTranslation } from 'react-i18next';
import { version as appVersion } from '../../../../package.json';
import { useModalFocus } from '../../../hooks/useModalFocus';
import { AccessTransparencyDialog, type LocalAccessService } from '../../shared/AccessTransparencyDialog';
import { AboutSettingsTab, AdvancedSettingsTab, EncryptionSettingsTab, LicenseSettingsTab, PrivacySettingsTab, ThemeSettingsTab } from './settings/SettingsTabs';
import { SyncSettingsPanel } from '../sync/SyncSettingsPanel';
import { useProxyChange } from './ProxyStatus';
import { applyProxySettings, applyVpnSettings } from '../../../services/networkSettings';
import { useMotionPolicy } from '../../../context/MotionContext';
import { MotionPane } from '../../shared/MotionPane';
import { LazyFeatureBoundary } from '../../shared/LazyFeatureBoundary';
import { SettingsSession } from './settings/SettingsTabs/SettingsSession';

interface SettingsModalProps {
    ownerId: string | null;
    isOpen: boolean;
    onClose: () => void;
    initialTab?: SettingsTab;
    focusSupporter?: boolean;
    target?: string;
}

const GeneralSettingsTab = lazy(() => import('./settings/SettingsTabs/GeneralSettingsTab'));
const WebDavSettingsTab = lazy(() => import('./settings/SettingsTabs/WebDavSettingsTab'));
const SharingSettingsTab = lazy(() => import('./settings/SettingsTabs/SharingSettingsTab'));
const ProxySettingsTab = lazy(() => import('./settings/SettingsTabs/ProxySettingsTab'));
const VpnSettingsTab = lazy(() => import('./settings/SettingsTabs/VpnSettingsTab'));
const SettingsControlSearch = lazy(() => import('./settings/SettingsControlSearch'));

export type SettingsTab = 'general' | 'privacy' | 'license' | 'advanced' | 'webdav' | 'themes' | 'proxy' | 'vpn' | 'encryption' | 'sharing' | 'sync' | 'about';

export function SettingsModal(props: SettingsModalProps) {
    return <OwnedSettingsModal key={props.ownerId ?? 'signed-out'} {...props} />;
}

function OwnedSettingsModal({ ownerId, isOpen, onClose, initialTab = 'general', target, focusSupporter = false }: SettingsModalProps) {
    const { settings, updateSetting, updateSettings, setCrashReportingConsent, resetSettings, isLoaded, persistenceStatus } = useSettings();
    const { reducedMotion, transition } = useMotionPolicy();
    const { t } = useTranslation();
    const { status: supporterStatus } = useSupporter();
    const tabLabel = (tab: SettingsTab) => tab === 'license'
        ? t(supporterStatus.ad_free ? 'supporter_license.purchased_title' : 'supporter_license.nav_title')
        : t(`settings.tab_${tab}`);
    const [activeTab, setActiveTab] = useState<SettingsTab>(initialTab);
    const [settingsSearch, setSettingsSearch] = useState('');
    const categoryGroups = [
        [t('ui_copy.nav_essentials'), [['general', Globe, 'General transfers language updates'], ['themes', Palette, 'Appearance colors themes']] as const],
        [t('ui_copy.nav_security'), [['privacy', Bug, 'Privacy telemetry crash reports consent'], ['encryption', Shield, 'Encryption vault security auto lock']] as const],
        [t('ui_copy.nav_connections'), [['sync', FolderSync, 'Folder sync local directories Telegram channels'], ['sharing', Link, 'Sharing links local server']] as const],
        [t('settings.tab_advanced'), [['advanced', Gauge, 'REST API proxy VPN WebDAV network integration Finder token port']] as const],
        [t('ui_copy.nav_support'), [['license', Key, 'Supporter lifetime license ad-free ads $5 PayPal recovery purchase'], ['about', Info, 'About diagnostics version updates']] as const],
    ] as const;
    const matchesCategory = (key: SettingsTab, keywords: string) =>
        `${key} ${keywords} ${tabLabel(key)}`.toLowerCase().includes(settingsSearch.trim().toLowerCase());
    const [showGeneralAdvanced, setShowGeneralAdvanced] = useState(false);
    const [accessTransparency, setAccessTransparency] = useState<LocalAccessService | null>(null);
    const modalRef = useRef<HTMLDivElement>(null);
    useModalFocus(modalRef, onClose, isOpen, !!accessTransparency);
    useEffect(() => {
        if (!target || !isOpen || !modalRef.current || activeTab !== initialTab) return;
        if (advanced.has(target)) setShowGeneralAdvanced(true);
        return focusSetting(modalRef.current, initialTab, t(target), target === 'v5.layout');
    }, [activeTab, initialTab, isOpen, target, t]);
    const [globalDomain, setGlobalDomain] = useState('');
    const [sessionId, setSessionId] = useState(0);
    const requested = isOpen ? initialTab : null;
    const [previousRequest, setPreviousRequest] = useState(requested);
    // Select the requested pane before committing it. Never briefly mount
    // the last tab's effects on reopen or reuse credentials during exit.
    if (requested !== previousRequest) {
        setPreviousRequest(requested);
        if (requested) setActiveTab(requested);
        else {
            setAccessTransparency(null);
            setSessionId(sessionId + 1);
        }
    }
    useEffect(() => {
        const container = modalRef.current;
        if (!isOpen || activeTab !== 'license' || !focusSupporter || !container) return;
        let frame = 0;
        const focusSection = () => {
            const section = container.querySelector<HTMLElement>('#desktop-supporter-section');
            if (!section) return;
            observer.disconnect();
            frame = window.requestAnimationFrame(() => {
                section.scrollIntoView({ block: 'start' });
                section.focus({ preventScroll: true });
            });
        };
        // The license section is loaded on demand, so it may mount after the tab.
        const observer = new MutationObserver(focusSection);
        observer.observe(container, { childList: true, subtree: true });
        focusSection();
        return () => { observer.disconnect(); window.cancelAnimationFrame(frame); };
    }, [activeTab, focusSupporter, isOpen]);
    const [networkApplyFailed, setNetworkApplyFailed] = useState<{ proxy: 'apply' | 'legacy' | null; vpn: boolean }>({ proxy: null, vpn: false });
    const [networkRetry, setNetworkRetry] = useState(0);
    const trackProxyChange = useProxyChange();
    const networkSettingsReady = isLoaded && persistenceStatus !== 'loading' && persistenceStatus !== 'error';
    // Diagnostics state
    const [diagLoading, setDiagLoading] = useState(false);

    // Reset, import and bandwidth edits can affect both native services
    // regardless of which tab is active. Preserve the ordered save queue.
    // Apply only loaded settings; startup defaults must not overwrite native state.
    useEffect(() => {
        if (!networkSettingsReady) return;
        let cancelled = false;
        const applying = applyProxySettings(settings);
        trackProxyChange(applying);
        void applying.then(
            () => { if (!cancelled) setNetworkApplyFailed(current => ({ ...current, proxy: null })); },
            error => {
                if (!cancelled) setNetworkApplyFailed(current => ({
                    ...current, proxy: error === 'proxy_legacy_password_requires_clear' ? 'legacy' : 'apply',
                }));
            },
        );
        return () => { cancelled = true; };
    }, [
        networkSettingsReady, networkRetry, trackProxyChange,
        settings.proxyEnabled, settings.proxyType, settings.proxyHost,
        settings.proxyPort, settings.proxyUsername, settings.proxyPassword,
    ]);

    useEffect(() => {
        if (!networkSettingsReady) return;
        let cancelled = false;
        void applyVpnSettings(settings).then(
            () => { if (!cancelled) setNetworkApplyFailed(current => ({ ...current, vpn: false })); },
            () => { if (!cancelled) setNetworkApplyFailed(current => ({ ...current, vpn: true })); },
        );
        return () => { cancelled = true; };
    }, [
        networkSettingsReady, networkRetry,
        settings.vpnMode, settings.timeoutMultiplier, settings.retryAttempts,
        settings.retryBaseBackoffSec, settings.retryMaxBackoffSec, settings.adaptivePolling,
        settings.pollingMinSec, settings.pollingMaxSec, settings.preferredDC,
        settings.dcFallbackAttempts, settings.floodWaitRespect, settings.peerCacheSize,
        settings.bandwidthLimitUpKBs, settings.bandwidthLimitDownKBs, settings.bandwidth_schedule, settings.bandwidthWindows, settings.chunkSizeKb,
        settings.keepAliveIntervalSec, settings.autoDetectVpn, settings.archiveMaxBytes,
    ]);

    return (
        <AnimatePresence initial={false}>
            {isOpen && (
                <MotionPane overlay
                    className="fixed inset-0 z-[100] flex items-center justify-center bg-app-overlay p-3 sm:p-6 backdrop-blur-sm"
                    onClick={onClose}
                >
                    <motion.div
                        ref={modalRef}
                        role="dialog"
                        aria-modal="true"
                        aria-labelledby="settings-dialog-title"
                        tabIndex={-1}
                        initial={{ opacity: reducedMotion ? 1 : 0 }}
                        animate={{ opacity: 1 }}
                        exit={{ opacity: 0 }}
                        transition={transition(160)}
                        data-ui-motion="settings-dialog"
                        className="quiet-raised settings-modal flex h-[min(760px,calc(100dvh-1.5rem))] w-[min(920px,calc(100vw-1.5rem))] flex-col overflow-hidden sm:h-[min(760px,calc(100dvh-3rem))] sm:w-[min(920px,calc(100vw-3rem))]"
                        onClick={e => e.stopPropagation()}
                    >
                        {/* Header */}
                        <div className="flex min-h-16 items-center justify-between border-b border-app-border-subtle px-4 py-4 sm:px-6">
                            <div>
                                <h2 id="settings-dialog-title" className="text-base font-semibold text-app-text">{t('settings.title')}</h2>
                                <p className="mt-0.5 text-xs text-app-text-tertiary">{tabLabel(activeTab)}</p>
                            </div>
                            <div className="ms-auto me-2"><HelpTip topic="settings" /></div>
                            <button
                                onClick={onClose}
                                aria-label={t('common.close')}
                                className="quiet-control p-2 text-app-text-secondary hover:text-app-text"
                            >
                                <X className="w-4 h-4" />
                            </button>
                        </div>

                        <div className="flex min-h-0 flex-1 flex-col sm:flex-row">
                        {/* Settings navigation */}
                        <aside className="settings-navigation max-h-52 shrink-0 overflow-y-auto border-b border-app-border-subtle bg-app-sidebar p-3 sm:max-h-none sm:w-56 sm:border-b-0 sm:border-e">
                            <nav aria-label={t('settings.title')}>
                            <div className="relative mb-3">
                                <Search className="pointer-events-none absolute start-2.5 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-app-text-tertiary" />
                                <input value={settingsSearch} onChange={(event) => setSettingsSearch(event.target.value)} type="search" placeholder={t('settings.find_category')} aria-label={t('settings.find_category')} className="quiet-control h-9 w-full border border-app-border bg-app-surface-sunken ps-8 pe-2 text-sm text-app-text outline-none focus:border-app-accent" />
                            </div>
                            {categoryGroups.map(([group, items]) => {
                                const visibleItems = items.filter(([key, , keywords]) => matchesCategory(key, keywords));
                                if (visibleItems.length === 0) return null;
                                return (
                                    <div key={group} className="mb-3">
                                        <div className="mb-1 px-2 text-[10px] font-semibold uppercase tracking-wider text-app-text-tertiary">{group}</div>
                                        {visibleItems.map(([key, Icon]) => (
                                            <button key={key} type="button" aria-current={activeTab === key ? 'page' : undefined} onClick={() => setActiveTab(key)} className={`quiet-control mb-0.5 flex w-full items-center gap-2.5 px-3 py-2 text-start text-sm font-medium ${activeTab === key ? 'bg-app-selected text-app-text' : 'text-app-text-secondary hover:text-app-text'}`}>
                                                <Icon className={`h-4 w-4 shrink-0 ${activeTab === key ? 'text-app-accent' : ''}`} />
                                                {tabLabel(key)}
                                            </button>
                                        ))}
                                    </div>
                                );
                            })}
                            {settingsSearch.trim() && <Suspense fallback={null}><SettingsControlSearch query={settingsSearch}
                                noCategory={categoryGroups.every(([, items]) => items.every(([key, , keywords]) => !matchesCategory(key, keywords)))}
                                openTab={(tab, advanced) => { if (advanced) setShowGeneralAdvanced(true); setActiveTab(tab); }} /></Suspense>}
                            </nav>
                        </aside>

                        {/* Body */}
                        <div className="relative min-w-0 flex-1 overflow-y-auto overflow-x-hidden px-4 py-5 sm:px-6 sm:py-6">
                            {((activeTab === 'proxy' && networkApplyFailed.proxy) || (activeTab === 'vpn' && networkApplyFailed.vpn)) && (
                                <div role="alert" className="mb-4 flex items-center justify-between gap-3 rounded-lg border border-app-danger/30 p-3 text-sm text-app-text">
                                    {activeTab === 'proxy' && networkApplyFailed.proxy === 'legacy' ? (
                                        <span>{t('settings.legacy_proxy_clear', { clear: t('settings.clear') })}</span>
                                    ) : (
                                        <>
                                            <span>{t('common.operation_failed')}</span>
                                            <button type="button" onClick={() => setNetworkRetry(value => value + 1)} className="quiet-control px-3 py-1.5">{t('common.retry')}</button>
                                        </>
                                    )}
                                </div>
                            )}
                            <SettingsSession key={sessionId}>
                                <AnimatePresence mode="sync" initial={false}>
                                    <MotionPane key={activeTab} settingsPane={activeTab} label={tabLabel(activeTab)} className="w-full">
                                        {activeTab !== 'license' && <h3 className="mb-4 text-app-title font-semibold text-app-text">{tabLabel(activeTab)}</h3>}

                                        <LazyFeatureBoundary>
                                            {activeTab === 'general' && (
                                                <GeneralSettingsTab
                                                    showGeneralAdvanced={showGeneralAdvanced}
                                                    openAdvanced={() => setActiveTab('advanced')}
                                                    openAccessInfo={() => setAccessTransparency('rest')}
                                                />
                                            )}
                                            {activeTab === 'proxy' && (
                                                <ProxySettingsTab
                                                    legacyPassword={networkApplyFailed.proxy === 'legacy'}
                                                    retryNetwork={() => setNetworkRetry(value => value + 1)}
                                                />
                                            )}
                                            {activeTab === 'vpn' && <VpnSettingsTab />}
                                            {activeTab === 'webdav' && <WebDavSettingsTab openAccessInfo={() => setAccessTransparency('webdav')} />}
                                            {activeTab === 'sharing' && (
                                                <SharingSettingsTab ownerId={ownerId} globalDomain={globalDomain} setGlobalDomain={setGlobalDomain} />
                                            )}
                                            {activeTab === 'license' && <LicenseSettingsTab />}

                                            {activeTab === 'privacy' && (
                                                <PrivacySettingsTab
                                                    crashReportingEnabled={settings.crashReportingEnabled}
                                                    onCrashReportingChange={() => setCrashReportingConsent(!settings.crashReportingEnabled)}
                                                    settings={settings}
                                                    onSettingsChange={updateSettings}
                                                    onSettingsSyncEnabledChange={enabled => updateSetting('telegramSettingsSyncEnabled', enabled)}
                                                />
                                            )}

                                            {activeTab === 'advanced' && (
                                                <AdvancedSettingsTab
                                                    onOpenApi={() => { setShowGeneralAdvanced(true); setActiveTab('general'); }}
                                                    onOpenWebDav={() => setActiveTab('webdav')}
                                                    onOpenProxy={() => setActiveTab('proxy')}
                                                    onOpenVpn={() => setActiveTab('vpn')}
                                                />
                                            )}
                                            {activeTab === 'encryption' && <EncryptionSettingsTab />}
                                            {activeTab === 'themes' && <ThemeSettingsTab />}
                                            {activeTab === 'sync' && <SyncSettingsPanel />}
                                            {activeTab === 'about' && (
                                                <AboutSettingsTab
                                                    appVersion={appVersion}
                                                    diagnosticsLoading={diagLoading}
                                                    t={t}
                                                    onCopyDiagnostics={async () => {
                                                        setDiagLoading(true);
                                                        try {
                                                            const diagnostics = await invoke<string>('cmd_get_system_diagnostics');
                                                            await navigator.clipboard.writeText(diagnostics);
                                                            toast.success(t('settings.diagnostics_copied'));
                                                        } catch (error) {
                                                            toast.error(t('settings.failed_prefix', { error }));
                                                        } finally {
                                                            setDiagLoading(false);
                                                        }
                                                    }}
                                                />
                                            )}
                                        </LazyFeatureBoundary>
                                    </MotionPane>
                                </AnimatePresence>
                            </SettingsSession>
                        </div>
                        </div>

                        {/* Footer */}
                        <div className="flex flex-wrap items-center justify-between gap-2 border-t border-app-border-subtle px-4 py-3 sm:px-6">
                            <button
                                onClick={resetSettings}
                                className="flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-xs text-telegram-subtext hover:text-red-400 hover:bg-red-500/10 transition font-medium"
                            >
                                <RotateCcw className="w-3.5 h-3.5" />
                                {t('settings.reset_defaults')}
                            </button>
                            <span role="status" className="flex items-center gap-1.5 text-metadata text-app-text-secondary">
                                {persistenceStatus === 'saved' && <Check className="h-3.5 w-3.5" aria-hidden="true" />}
                                {t(persistenceStatus === 'saved' ? 'settings.saved' : persistenceStatus === 'saving' ? 'settings.saving' : persistenceStatus === 'error' ? 'common.operation_failed' : 'common.loading')}
                            </span>
                            <button
                                onClick={onClose}
                                className="px-4 py-1.5 rounded-lg text-xs font-medium bg-telegram-primary text-app-accent-contrast hover:bg-telegram-primary/90 transition"
                            >
                                {t('settings.done')}
                            </button>
                        </div>
                    </motion.div>
                </MotionPane>
            )}
            {isOpen && accessTransparency && <AccessTransparencyDialog service={accessTransparency} onClose={() => setAccessTransparency(null)} />}
        </AnimatePresence>
    );
}
