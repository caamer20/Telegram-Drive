import i18n from '../../../../../i18n';
import { useState, useEffect } from 'react';
import { Zap, Activity, Wifi, ChevronDown } from 'lucide-react';
import { invoke } from '@tauri-apps/api/core';
import { useSettings } from '../../../../../context/SettingsContext';
import { useTranslation } from 'react-i18next';
import { BandwidthSettings } from '../BandwidthSettings';
import { useSettingsSession } from './SettingsSession';

export default function VpnSettingsTab() {
    const { active } = useSettingsSession();
    const { t } = useTranslation();
    const { settings, updateSetting } = useSettings();
    const [latencyMs, setLatencyMs] = useState<number | null>(null);
    const [vpnDetected, setVpnDetected] = useState<boolean | null>(null);

    // Poll latency when VPN tab is active
    useEffect(() => {
        if (!active) return;
        let cancelled = false;
        const check = async () => {
            try {
                const ms = await invoke<number>('cmd_check_latency');
                if (!cancelled) setLatencyMs(ms);
            } catch { if (!cancelled) setLatencyMs(null); }
        };
        check();
        const interval = setInterval(check, 5000);
        return () => { cancelled = true; clearInterval(interval); };
    }, [active]);
    // Detect VPN interfaces when VPN tab opens
    useEffect(() => {
        if (!active) return;
        let cancelled = false;
        const detect = async () => {
            try {
                const found = await invoke<boolean>('cmd_detect_vpn');
                if (!cancelled) setVpnDetected(found);
            } catch { if (!cancelled) setVpnDetected(null); }
        };
        detect();
        return () => { cancelled = true; };
    }, [active]);

    return (
        <section className="w-full space-y-3">
            <h3 className="text-xs font-semibold text-telegram-subtext uppercase tracking-wider flex items-center gap-2">
                <Zap className="w-3.5 h-3.5" />
                {t('settings.vpn_optimizer')}
                {latencyMs !== null && (
                    <span className={`ml-auto text-[10px] font-mono px-1.5 py-0.5 rounded-full ${
                        latencyMs < 0 ? 'bg-red-500/10 text-red-400' :
                        latencyMs < 100 ? 'bg-green-500/10 text-green-400' :
                        latencyMs < 300 ? 'bg-yellow-500/10 text-yellow-400' :
                        'bg-red-500/10 text-red-400'
                    }`}>
                        <Activity className="w-3 h-3 inline mr-0.5" />
                        {latencyMs < 0 ? i18n.t("settings.offline") : `${latencyMs}ms`}
                    </span>
                )}
            </h3>

            {/* Master Toggle */}
            <div className="flex items-center justify-between p-3 rounded-lg bg-telegram-hover/50">
                <div className="flex items-center gap-2">
                    <div className={`w-2 h-2 rounded-full ${settings.vpnMode ? 'bg-emerald-400 shadow-[0_0_6px_rgba(52,211,153,0.5)]' : 'bg-gray-500'}`} />
                    <div>
                        <p className="text-sm text-telegram-text font-medium">{t('settings.vpn_mode')}</p>
                        <p className="text-xs text-telegram-subtext">{t('settings.vpn_mode_desc')}</p>
                    </div>
                </div>
                <button
                    type="button" role="switch" aria-checked={settings.vpnMode} aria-label={t('settings.vpn_mode')}
                    onClick={() => updateSetting('vpnMode', !settings.vpnMode)}
                    className={`relative w-11 h-6 rounded-full transition-colors duration-200 ${settings.vpnMode ? 'bg-emerald-500' : 'bg-telegram-border'}`}
                >
                    <span className={`absolute top-0.5 start-0.5 w-5 h-5 rounded-full bg-white shadow transition-transform duration-200 ${settings.vpnMode ? 'translate-x-5 rtl:-translate-x-5' : 'translate-x-0'}`} />
                </button>
            </div>

            <BandwidthSettings />

            {settings.vpnMode && (<>
                {/* Timeout Multiplier */}
                <div className="p-3 rounded-lg bg-telegram-hover/50 space-y-2">
                    <div className="flex items-center justify-between">
                        <div>
                            <p className="text-sm text-telegram-text font-medium">{t('settings.timeout_multiplier')}</p>
                            <p className="text-xs text-telegram-subtext">{t('settings.timeout_multiplier_desc')}</p>
                        </div>
                        <span className="text-sm text-telegram-primary font-mono font-medium">{settings.timeoutMultiplier}×</span>
                    </div>
                    <input type="range" min="1" max="5" step="1" value={settings.timeoutMultiplier}
                        aria-label={t('settings.timeout_multiplier')}
                        onChange={e => updateSetting('timeoutMultiplier', parseInt(e.target.value))}
                        className="w-full h-1.5 rounded-full appearance-none bg-telegram-border accent-telegram-primary cursor-pointer" />
                </div>

                {/* Retry Attempts */}
                <div className="p-3 rounded-lg bg-telegram-hover/50 space-y-2">
                    <div className="flex items-center justify-between">
                        <div>
                            <p className="text-sm text-telegram-text font-medium">{t('settings.retry_attempts')}</p>
                            <p className="text-xs text-telegram-subtext">{t('settings.retry_attempts_desc')}</p>
                        </div>
                        <span className="text-sm text-telegram-primary font-mono font-medium">{settings.retryAttempts}</span>
                    </div>
                    <input type="range" min="0" max="5" step="1" value={settings.retryAttempts}
                        aria-label={t('settings.retry_attempts')}
                        onChange={e => updateSetting('retryAttempts', parseInt(e.target.value))}
                        className="w-full h-1.5 rounded-full appearance-none bg-telegram-border accent-telegram-primary cursor-pointer" />
                </div>

                {/* Backoff Settings */}
                <div className="p-3 rounded-lg bg-telegram-hover/50 space-y-2">
                    <p className="text-sm text-telegram-text font-medium">{t('settings.retry_backoff')}</p>
                    <div className="flex items-center justify-between">
                        <p className="text-xs text-telegram-subtext">{t('settings.base_delay')}</p>
                        <span className="text-xs text-telegram-primary font-mono">{settings.retryBaseBackoffSec}s</span>
                    </div>
                    <input type="range" min="0.5" max="5" step="0.5" value={settings.retryBaseBackoffSec}
                        aria-label={t('settings.base_delay')}
                        onChange={e => updateSetting('retryBaseBackoffSec', parseFloat(e.target.value))}
                        className="w-full h-1.5 rounded-full appearance-none bg-telegram-border accent-telegram-primary cursor-pointer" />
                    <div className="flex items-center justify-between">
                        <p className="text-xs text-telegram-subtext">{t('settings.max_delay')}</p>
                        <span className="text-xs text-telegram-primary font-mono">{settings.retryMaxBackoffSec}s</span>
                    </div>
                    <input type="range" min="8" max="60" step="2" value={settings.retryMaxBackoffSec}
                        aria-label={t('settings.max_delay')}
                        onChange={e => updateSetting('retryMaxBackoffSec', parseInt(e.target.value))}
                        className="w-full h-1.5 rounded-full appearance-none bg-telegram-border accent-telegram-primary cursor-pointer" />
                </div>

                {/* Preferred DC */}
                <div className="flex items-center justify-between p-3 rounded-lg bg-telegram-hover/50">
                    <div>
                        <p className="text-sm text-telegram-text font-medium">{t('settings.preferred_dc')}</p>
                        <p className="text-xs text-telegram-subtext">{t('settings.preferred_dc_desc')}</p>
                    </div>
                    <div className="relative">
                        <select
                            value={settings.preferredDC}
                            onChange={e => updateSetting('preferredDC', e.target.value as typeof settings.preferredDC)}
                            aria-label={t('settings.preferred_dc')}
                            className="appearance-none bg-telegram-bg border border-telegram-border rounded-md pl-3 pr-8 py-1.5 text-sm text-telegram-text focus:outline-none focus:border-telegram-primary/50 transition cursor-pointer"
                        >
                            <option value="auto">{t('settings.auto')}</option>
                            <option value="dc1">DC 1</option>
                            <option value="dc2">DC 2</option>
                            <option value="dc3">DC 3</option>
                            <option value="dc4">DC 4</option>
                            <option value="dc5">DC 5</option>
                        </select>
                        <ChevronDown className="w-4 h-4 text-telegram-subtext absolute right-2.5 top-1/2 -translate-y-1/2 pointer-events-none" />
                    </div>
                </div>

                {/* DC Fallback Attempts */}
                <div className="p-3 rounded-lg bg-telegram-hover/50 space-y-2">
                    <div className="flex items-center justify-between">
                        <div>
                            <p className="text-sm text-telegram-text font-medium">{t('settings.dc_fallback_attempts')}</p>
                            <p className="text-xs text-telegram-subtext">{t('settings.dc_fallback_desc')}</p>
                        </div>
                        <span className="text-sm text-telegram-primary font-mono font-medium">{settings.dcFallbackAttempts}</span>
                    </div>
                    <input type="range" min="1" max="4" step="1" value={settings.dcFallbackAttempts}
                        aria-label={t('settings.dc_fallback_attempts')}
                        onChange={e => updateSetting('dcFallbackAttempts', parseInt(e.target.value))}
                        className="w-full h-1.5 rounded-full appearance-none bg-telegram-border accent-telegram-primary cursor-pointer" />
                </div>

                {/* Flood Wait */}
                <div className="flex items-center justify-between p-3 rounded-lg bg-telegram-hover/50">
                    <div>
                        <p className="text-sm text-telegram-text font-medium">{t('settings.respect_flood')}</p>
                        <p className="text-xs text-telegram-subtext">{t('settings.respect_flood_desc')}</p>
                    </div>
                    <button
                        type="button" role="switch" aria-checked={settings.floodWaitRespect} aria-label={t('settings.respect_flood')}
                        onClick={() => updateSetting('floodWaitRespect', !settings.floodWaitRespect)}
                        className={`relative w-11 h-6 rounded-full transition-colors duration-200 ${settings.floodWaitRespect ? 'bg-telegram-primary' : 'bg-telegram-border'}`}
                    >
                        <span className={`absolute top-0.5 start-0.5 w-5 h-5 rounded-full bg-white shadow transition-transform duration-200 ${settings.floodWaitRespect ? 'translate-x-5 rtl:-translate-x-5' : 'translate-x-0'}`} />
                    </button>
                </div>

                {/* Chunk Size */}
                <div className="flex items-center justify-between p-3 rounded-lg bg-telegram-hover/50">
                    <div>
                        <p className="text-sm text-telegram-text font-medium">{t('settings.transfer_chunk_size')}</p>
                        <p className="text-xs text-telegram-subtext">{t('settings.chunk_size_desc')}</p>
                    </div>
                    <div className="relative">
                        <select
                            value={settings.chunkSizeKb}
                            onChange={e => updateSetting('chunkSizeKb', parseInt(e.target.value))}
                            aria-label={t('settings.transfer_chunk_size')}
                            className="appearance-none bg-telegram-bg border border-telegram-border rounded-md pl-3 pr-8 py-1.5 text-sm text-telegram-text focus:outline-none focus:border-telegram-primary/50 transition cursor-pointer"
                        >
                            <option value={128}>128 KB</option>
                            <option value={256}>256 KB</option>
                            <option value={512}>512 KB</option>
                        </select>
                        <ChevronDown className="w-4 h-4 text-telegram-subtext absolute right-2.5 top-1/2 -translate-y-1/2 pointer-events-none" />
                    </div>
                </div>

                {/* Keep-Alive */}
                <div className="p-3 rounded-lg bg-telegram-hover/50 space-y-2">
                    <div className="flex items-center justify-between">
                        <div>
                            <p className="text-sm text-telegram-text font-medium">{t('settings.keep_alive')}</p>
                            <p className="text-xs text-telegram-subtext">{t('settings.keep_alive_desc')}</p>
                        </div>
                        <span className="text-sm text-telegram-primary font-mono font-medium">
                            {settings.keepAliveIntervalSec === 0 ? t('settings.off') : `${settings.keepAliveIntervalSec}s`}
                        </span>
                    </div>
                    <input type="range" min="0" max="120" step="15" value={settings.keepAliveIntervalSec}
                        aria-label={t('settings.keep_alive')}
                        onChange={e => updateSetting('keepAliveIntervalSec', parseInt(e.target.value))}
                        className="w-full h-1.5 rounded-full appearance-none bg-telegram-border accent-telegram-primary cursor-pointer" />
                </div>

                {/* Archive Size Limit */}
                <div className="p-3 rounded-lg bg-telegram-hover/50 space-y-2">
                    <div className="flex items-center justify-between">
                        <div>
                            <p className="text-sm text-telegram-text font-medium">{t('settings.bulk_archive_limit')}</p>
                            <p className="text-xs text-telegram-subtext">{t('settings.bulk_archive_desc')}</p>
                        </div>
                        <span className="text-sm text-telegram-primary font-mono font-medium">
                            {settings.archiveMaxBytes === 0 ? t('settings.unlimited') : `${settings.archiveMaxBytes} MiB`}
                        </span>
                    </div>
                    <input type="range" min="0" max="2048" step="64" value={settings.archiveMaxBytes}
                        aria-label={t('settings.bulk_archive_limit')}
                        onChange={e => updateSetting('archiveMaxBytes', parseInt(e.target.value))}
                        className="w-full h-1.5 rounded-full appearance-none bg-telegram-border accent-telegram-primary cursor-pointer" />
                </div>

                {/* VPN detection status (the diagnostic runs when this tab opens). */}
                <div className="flex items-center justify-between p-3 rounded-lg bg-telegram-hover/50">
                    <div className="flex items-center gap-2">
                        <Wifi className="w-4 h-4 text-telegram-subtext" />
                        <div>
                            <p className="text-sm text-telegram-text font-medium">{t('settings.auto_detect_vpn')}</p>
                            <p className="text-xs text-telegram-subtext">
                                {vpnDetected === true ? t('settings.vpn_detected') : vpnDetected === false ? t('settings.no_vpn_detected') : t('settings.checking')}
                            </p>
                        </div>
                    </div>
                </div>
            </>)}
        </section>
    );
}
