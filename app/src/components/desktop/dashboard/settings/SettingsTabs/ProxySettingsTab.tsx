import i18n from '../../../../../i18n';
import { useState, useEffect } from 'react';
import { RefreshCw, Shield, ChevronDown, Loader2, Play } from 'lucide-react';
import { invoke } from '@tauri-apps/api/core';
import { toast } from 'sonner';
import { useSettings } from '../../../../../context/SettingsContext';
import { useTranslation } from 'react-i18next';
import { userFacingError } from '../../../../../services/userFacingError';
import { clearProxyPassword } from '../../../../../services/networkSettings';
import { useSettingsSession } from './SettingsSession';

export default function ProxySettingsTab({ legacyPassword, retryNetwork }: {
    legacyPassword: boolean;
    retryNetwork: () => void;
}) {
    const { active } = useSettingsSession();
    const { t } = useTranslation();
    const { settings, updateSetting } = useSettings();
    const [proxyStatus, setProxyStatus] = useState<{ reachable: boolean; latency_ms: number } | null>(null);
    const [isTestingProxy, setIsTestingProxy] = useState(false);
    const [clearingProxyPassword, setClearingProxyPassword] = useState(false);
    const [reconnecting, setReconnecting] = useState(false);

    // Poll proxy status when Proxy tab is active
    useEffect(() => {
        if (!active) return;
        let cancelled = false;
        const checkProxy = async () => {
            if (!settings.proxyEnabled || !settings.proxyLiveStateEnabled) {
                setProxyStatus(null);
                return;
            }
            try {
                const status = await invoke<{ reachable: boolean; latency_ms: number }>('cmd_get_proxy_status');
                if (!cancelled) setProxyStatus(status);
            } catch {
                if (!cancelled) setProxyStatus({ reachable: false, latency_ms: -1 });
            }
        };
        checkProxy();
        const interval = setInterval(checkProxy, 5000);
        return () => { cancelled = true; clearInterval(interval); };
    }, [active, settings.proxyEnabled, settings.proxyLiveStateEnabled]);

    return (
        <section className="w-full space-y-3">
            <h3 className="text-xs font-semibold text-telegram-subtext uppercase tracking-wider flex items-center gap-2">
                <Shield className="w-3.5 h-3.5" />
                {t('settings.proxy_config')}
            </h3>

            {/* Enable Proxy */}
            <div className="flex items-center justify-between p-3 rounded-lg bg-telegram-hover/50">
                <div className="flex items-center gap-2">
                    <div className={`w-2.5 h-2.5 rounded-full ${
                        !settings.proxyEnabled || !settings.proxyLiveStateEnabled
                            ? 'bg-gray-500'
                            : !proxyStatus
                                ? 'bg-amber-400 animate-pulse shadow-[0_0_6px_rgba(251,191,36,0.5)]'
                                : proxyStatus.reachable
                                    ? 'bg-green-400 shadow-[0_0_6px_rgba(74,222,128,0.5)]'
                                    : 'bg-red-500 shadow-[0_0_6px_rgba(239,68,68,0.5)]'
                    }`} />
                    <div>
                        <div className="flex items-center gap-2">
                            <p className="text-sm text-telegram-text font-medium">{t('common.enable_proxy')}</p>
                            {settings.proxyEnabled && (
                                <span className="text-[10px] px-1.5 py-0.5 rounded bg-white/5 text-telegram-subtext font-mono">
                                    {!settings.proxyLiveStateEnabled
                                        ? t('settings.proxy_status_off') || i18n.t("settings.off")
                                        : !proxyStatus
                                            ? t('settings.checking')
                                            : proxyStatus.reachable
                                                ? `${t('settings.proxy_status_connected')} (${proxyStatus.latency_ms}ms)`
                                                : t('settings.proxy_status_unreachable')}
                                </span>
                            )}
                        </div>
                        <p className="text-xs text-telegram-subtext">{t('settings.enable_proxy_desc')}</p>
                    </div>
                </div>
                <button
                    type="button" role="switch" aria-checked={settings.proxyEnabled} aria-label={t('common.enable_proxy')}
                    onClick={() => updateSetting('proxyEnabled', !settings.proxyEnabled)}
                    className={`relative w-11 h-6 rounded-full transition-colors duration-200 ${settings.proxyEnabled ? 'bg-telegram-primary' : 'bg-telegram-border'}`}
                >
                    <span className={`absolute top-0.5 start-0.5 w-5 h-5 rounded-full bg-white shadow transition-transform duration-200 ${settings.proxyEnabled ? 'translate-x-5 rtl:-translate-x-5' : 'translate-x-0'}`} />
                </button>
            </div>

            {/* Live Connection Monitoring */}
            {settings.proxyEnabled && (
                <div className="flex items-center justify-between p-3 rounded-lg bg-telegram-hover/50">
                    <div>
                        <p className="text-sm text-telegram-text font-medium">{t('settings.live_state')}</p>
                        <p className="text-xs text-telegram-subtext">{t('settings.live_state_desc')}</p>
                    </div>
                    <button
                        type="button" role="switch" aria-checked={settings.proxyLiveStateEnabled} aria-label={t('settings.live_state')}
                        onClick={() => updateSetting('proxyLiveStateEnabled', !settings.proxyLiveStateEnabled)}
                        className={`relative w-11 h-6 rounded-full transition-colors duration-200 ${settings.proxyLiveStateEnabled ? 'bg-telegram-primary' : 'bg-telegram-border'}`}
                    >
                        <span className={`absolute top-0.5 start-0.5 w-5 h-5 rounded-full bg-white shadow transition-transform duration-200 ${settings.proxyLiveStateEnabled ? 'translate-x-5 rtl:-translate-x-5' : 'translate-x-0'}`} />
                    </button>
                </div>
            )}

            {/* Proxy Type */}
            <div className="flex items-center justify-between p-3 rounded-lg bg-telegram-hover/50">
                <div>
                    <p className="text-sm text-telegram-text font-medium">{t('common.proxy_type')}</p>
                    <p className="text-xs text-telegram-subtext">
                        {settings.proxyType === 'socks5'
                            ? t('settings.socks5_desc')
                            : t('settings.http_bridge_desc')}
                    </p>
                </div>
                <div className="relative">
                    <select
                        value={settings.proxyType}
                        onChange={e => updateSetting('proxyType', e.target.value as 'socks5' | 'http' | 'https')}
                        aria-label={t('common.proxy_type')}
                        className="appearance-none bg-telegram-bg border border-telegram-border rounded-md pl-3 pr-8 py-1.5 text-sm text-telegram-text focus:outline-none focus:border-telegram-primary/50 transition cursor-pointer"
                    >
                        <option value="socks5">SOCKS5</option>
                        <option value="http">HTTP</option>
                        <option value="https">HTTPS</option>
                    </select>
                    <ChevronDown className="w-4 h-4 text-telegram-subtext absolute right-2.5 top-1/2 -translate-y-1/2 pointer-events-none" />
                </div>
            </div>

            {/* Host */}
            <div className="flex items-center justify-between p-3 rounded-lg bg-telegram-hover/50">
                <div>
                    <p className="text-sm text-telegram-text font-medium">{t('common.host')}</p>
                    <p className="text-xs text-telegram-subtext">{t('settings.host_desc')}</p>
                </div>
                <input
                    type="text"
                    placeholder="e.g. 127.0.0.1"
                    value={settings.proxyHost}
                    onChange={e => updateSetting('proxyHost', e.target.value)}
                    className="w-40 bg-telegram-bg border border-telegram-border rounded-md px-2 py-1 text-sm text-telegram-text text-right focus:outline-none focus:border-telegram-primary/50 transition placeholder:text-telegram-subtext/40"
                />
            </div>

            {/* Port */}
            <div className="flex items-center justify-between p-3 rounded-lg bg-telegram-hover/50">
                <div>
                    <p className="text-sm text-telegram-text font-medium">{t('common.port')}</p>
                    <p className="text-xs text-telegram-subtext">{t('settings.port_desc')}</p>
                </div>
                <input
                    type="number"
                    min="1"
                    max="65535"
                    aria-label={t('common.port')}
                            value={settings.proxyPort}
                    onChange={e => updateSetting('proxyPort', Math.max(1, Math.min(65535, parseInt(e.target.value) || 1080)))}
                    className="w-20 bg-telegram-bg border border-telegram-border rounded-md px-2 py-1 text-sm text-telegram-text text-center focus:outline-none focus:border-telegram-primary/50 transition"
                />
            </div>

            {/* SOCKS5/HTTP auth fields */}
            <div className="flex items-center justify-between p-3 rounded-lg bg-telegram-hover/50">
                <div>
                    <p className="text-sm text-telegram-text font-medium">{t('common.username')}</p>
                    <p className="text-xs text-telegram-subtext">{t('settings.optional')}</p>
                </div>
                <input
                    type="text"
                    placeholder={t('settings.optional')}
                    value={settings.proxyUsername}
                    onChange={e => updateSetting('proxyUsername', e.target.value)}
                    className="w-40 bg-telegram-bg border border-telegram-border rounded-md px-2 py-1 text-sm text-telegram-text text-right focus:outline-none focus:border-telegram-primary/50 transition placeholder:text-telegram-subtext/40"
                />
            </div>
            <div className="flex items-center justify-between p-3 rounded-lg bg-telegram-hover/50">
                <div>
                    <p className="text-sm text-telegram-text font-medium">{t('common.password')}</p>
                    <p className="text-xs text-telegram-subtext">{t('settings.optional')}</p>
                </div>
                <div className="flex items-center gap-2">
                    <input
                        type="password"
                        placeholder={t('settings.optional')}
                        value={settings.proxyPassword}
                        onChange={e => updateSetting('proxyPassword', e.target.value)}
                        className="w-40 bg-telegram-bg border border-telegram-border rounded-md px-2 py-1 text-sm text-telegram-text text-right focus:outline-none focus:border-telegram-primary/50 transition placeholder:text-telegram-subtext/40"
                    />
                    <button
                        type="button"
                        aria-label={`${t('settings.clear')} ${t('common.password')}`}
                        title={`${t('settings.clear')} ${t('common.password')}`}
                        disabled={clearingProxyPassword}
                        onClick={async () => {
                            setClearingProxyPassword(true);
                            try {
                                await clearProxyPassword();
                                if (legacyPassword) {
                                    // Clear the old endpoint's credential, then apply the user's current draft.
                                    retryNetwork();
                                } else {
                                    updateSetting('proxyPassword', '');
                                }
                            } catch (error) {
                                toast.error(userFacingError(error, t));
                            } finally {
                                setClearingProxyPassword(false);
                            }
                        }}
                        className="rounded-md border border-telegram-border px-2 py-1 text-xs text-telegram-subtext transition hover:border-telegram-primary/50 hover:text-telegram-text"
                    >
                        {t('settings.clear')}
                    </button>
                </div>
            </div>

            {/* Info note */}
            <div className="p-3 rounded-lg bg-yellow-500/5 border border-yellow-500/10 space-y-3">
                <p className="text-[11px] text-yellow-400/70 leading-relaxed">
                    {t('settings.proxy_reconnect_note')}
                </p>
                <div className="flex items-center gap-2">
                    <button
                        onClick={async () => {
                            setReconnecting(true);
                            try {
                                const ok = await invoke<boolean>('cmd_reconnect_with_network_settings');
                                if (ok) {
                                    toast.success(t('settings.reconnect_success_toast'));
                                } else {
                                    toast.error(t('settings.reconnect_failed_toast'));
                                }
                            } catch (e) {
                                toast.error(t('settings.reconnect_failed_err_toast', { error: e }));
                            } finally {
                                setReconnecting(false);
                            }
                        }}
                        disabled={reconnecting}
                        className="flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-xs font-medium bg-telegram-primary/10 text-telegram-primary hover:bg-telegram-primary/20 transition disabled:opacity-50 disabled:cursor-not-allowed"
                    >
                        {reconnecting ? (
                            <>
                                <Loader2 className="w-3 h-3 animate-spin" />
                                {t('settings.reconnecting')}
                            </>
                        ) : (
                            <>
                                <RefreshCw className="w-3 h-3" />
                                {t('settings.reconnect_now')}
                            </>
                        )}
                    </button>
                    <button
                        onClick={async () => {
                            setIsTestingProxy(true);
                            try {
                                const success = await invoke<boolean>('cmd_test_proxy_traffic');
                                if (success) {
                                    toast.success(t('settings.proxy_test_success'));
                                } else {
                                    toast.error(t('settings.proxy_test_failed'));
                                }
                            } catch (e) {
                                toast.error(`Error testing proxy: ${e}`);
                            } finally {
                                setIsTestingProxy(false);
                            }
                        }}
                        disabled={isTestingProxy || reconnecting || !settings.proxyEnabled}
                        className="flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-xs font-medium bg-white/5 text-telegram-text hover:bg-white/10 transition disabled:opacity-30 disabled:cursor-not-allowed"
                    >
                        {isTestingProxy ? (
                            <>
                                <Loader2 className="w-3 h-3 animate-spin" />
                                {t('settings.proxy_testing')}
                            </>
                        ) : (
                            <>
                                <Play className="w-3.5 h-3.5" />
                                {t('settings.test_connection')}
                            </>
                        )}
                    </button>
                </div>
            </div>
        </section>
    );
}
