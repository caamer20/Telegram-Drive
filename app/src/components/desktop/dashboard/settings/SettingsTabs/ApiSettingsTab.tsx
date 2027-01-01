import { openFromButton } from '../../../../shared/dialogTrigger';
import { Globe, Key, Copy, Check, RefreshCw, Info } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { useApiSettingsTab } from './useApiSettingsTab';

export default function ApiSettingsTab({ openAccessInfo }: { openAccessInfo: () => void }) {
    const { t } = useTranslation();
    const {
        apiSettings, apiPort, setApiPort, apiLoading, generatedKey, keyCopied,
        handleApiToggle, handlePortApply, handleGenerateKey, handleCopyKey
    } = useApiSettingsTab();

    return (
        <section className="space-y-3">
            <h3 className="text-xs font-semibold text-telegram-subtext uppercase tracking-wider flex items-center gap-2">
                <Globe className="w-3.5 h-3.5" />
                {t('settings.rest_api')}
            </h3>

            {/* Enable Toggle */}
            <div className="flex items-center justify-between p-3 rounded-lg bg-telegram-hover/50">
                <div className="flex items-center gap-2">
                    <div className={`w-2 h-2 rounded-full ${apiSettings.running ? 'bg-green-400 shadow-[0_0_6px_rgba(74,222,128,0.5)]' : 'bg-gray-500'}`} />
                    <div>
                        <p className="text-sm text-telegram-text font-medium">{t('settings.enable_api_server')}</p>
                        <p className="text-xs text-telegram-subtext">
                            {apiSettings.running ? t('settings.api_running', { port: apiSettings.port }) : t('settings.api_stopped')}
                        </p>
                    </div>
                </div>
                <button
                    type="button" role="switch" aria-checked={apiSettings.enabled} aria-label={t('settings.enable_api_server')}
                    onClick={handleApiToggle}
                    disabled={apiLoading}
                    className={`relative w-11 h-6 rounded-full transition-colors duration-200 ${apiSettings.enabled ? 'bg-telegram-primary' : 'bg-telegram-border'} disabled:opacity-50`}
                >
                    <span className={`absolute top-0.5 start-0.5 w-5 h-5 rounded-full bg-white shadow transition-transform duration-200 ${apiSettings.enabled ? 'translate-x-5 rtl:-translate-x-5' : 'translate-x-0'}`} />
                </button>
            </div>

            {apiSettings.last_error && (
                <div className="rounded-lg border border-red-500/20 bg-red-500/5 p-3">
                    <p className="text-xs font-medium text-red-300">{t('settings.webdav_last_error')}</p>
                    <p className="mt-1 break-words font-mono text-[11px] text-red-300/80">{apiSettings.last_error}</p>
                </div>
            )}

            {/* Port */}
            <div className="flex items-center justify-between p-3 rounded-lg bg-telegram-hover/50">
                <div>
                    <p className="text-sm text-telegram-text font-medium">{t('common.port')}</p>
                    <p className="text-xs text-telegram-subtext">1024 - 65535</p>
                </div>
                <div className="flex items-center gap-2">
                    <input
                        type="number"
                        min="1024"
                        max="65535"
                        aria-label={t('common.port')}
                        value={apiPort}
                        disabled={apiLoading}
                        onChange={e => setApiPort(e.target.value)}
                        onBlur={handlePortApply}
                        onKeyDown={e => { if (e.key === 'Enter') handlePortApply(); }}
                        className="w-20 bg-telegram-bg border border-telegram-border rounded-md px-2 py-1 text-sm text-telegram-text text-center focus:outline-none focus:border-telegram-primary/50 transition"
                    />
                </div>
            </div>

            {/* API Key */}
            <div className="p-3 rounded-lg bg-telegram-hover/50 space-y-2.5">
                <div className="flex items-center justify-between">
                    <div className="flex items-center gap-2">
                        <Key className="w-4 h-4 text-telegram-subtext" />
                        <div>
                            <p className="text-sm text-telegram-text font-medium">{t('settings.api_key')}</p>
                            <p className="text-xs text-telegram-subtext">
                                {apiSettings.key_set ? t('settings.api_key_configured') : t('settings.api_key_unset')}
                            </p>
                        </div>
                    </div>
                    <button
                        onClick={handleGenerateKey}
                        disabled={apiLoading}
                        className="flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-xs font-medium bg-telegram-primary/10 text-telegram-primary hover:bg-telegram-primary/20 transition"
                    >
                        <RefreshCw className="w-3 h-3" />
                        {apiSettings.key_set ? t('settings.regenerate') : t('settings.generate')}
                    </button>
                </div>

                {/* One-time key reveal */}
                {generatedKey && (
                    <div className="mt-2 p-2.5 bg-telegram-bg rounded-lg border border-yellow-500/20">
                        <p className="text-[10px] text-yellow-400/80 uppercase tracking-wider font-semibold mb-1.5">
                            {t('settings.api_copy_alert')}
                        </p>
                        <div className="flex items-center gap-2">
                            <code className="flex-1 text-xs text-telegram-text font-mono bg-telegram-hover rounded px-2 py-1.5 overflow-x-auto select-all">
                                {generatedKey}
                            </code>
                            <button
                                onClick={handleCopyKey}
                                className="p-1.5 rounded-md hover:bg-telegram-hover text-telegram-subtext hover:text-telegram-text transition flex-shrink-0"
                                title="Copy to clipboard"
                            >
                                {keyCopied ? <Check className="w-4 h-4 text-green-400" /> : <Copy className="w-4 h-4" />}
                            </button>
                        </div>
                    </div>
                )}
            </div>
            <button type="button" onClick={openFromButton(openAccessInfo)} className="quiet-control flex w-full items-center justify-center gap-2 border border-app-border-subtle px-3 py-2 text-xs font-medium text-app-accent"><Info className="h-3.5 w-3.5" aria-hidden="true" />{t('access_copy.rest_open')}</button>
        </section>
    );
}
