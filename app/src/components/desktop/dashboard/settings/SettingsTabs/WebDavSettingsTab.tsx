import { openFromButton } from '../../../../shared/dialogTrigger';
import { HardDrive, Key, Copy, Check, RefreshCw, Info, Loader2 } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { SettingsRow, SettingsToggle } from '../SettingsControls';
import { useWebDavSettingsTab } from './useWebDavSettingsTab';

export default function WebDavSettingsTab({ openAccessInfo }: { openAccessInfo: () => void }) {
    const { t } = useTranslation();
    const {
        webDavSettings, webDavPort, setWebDavPort, webDavLoading, webDavGenerating,
        generatedWebDavUrl, webDavUrlCopied, generateWebDavLink, handleWebDavToggle,
        handleWebDavPortApply, handleWebDavWriteToggle, handleEncryptedAccess, handleCopyWebDavUrl
    } = useWebDavSettingsTab();

    return (
        <section className="w-full space-y-4">
            <div className="flex items-start gap-3 rounded-lg border border-telegram-primary/20 bg-telegram-primary/5 p-3">
                <HardDrive className="mt-0.5 h-4 w-4 shrink-0 text-telegram-primary" />
                <div>
                    <h3 className="text-sm font-semibold text-telegram-text">{t('settings.webdav_title')}</h3>
                    <p className="mt-1 text-xs leading-relaxed text-telegram-subtext">{t('settings.webdav_description')}</p>
                    <p className="mt-1 text-[11px] text-telegram-primary">{t('settings.webdav_local_only')}</p>
                    <p className="mt-2 text-xs leading-relaxed text-telegram-subtext"><strong className="text-telegram-text">Use WebDAV, not SMB.</strong> Connect with the complete generated <code>/dav/&lt;token&gt;/</code> URL. Finder's Guest/anonymous login has no token and will show an empty location; no guest account is created.</p>
                </div>
            </div>
            <button type="button" onClick={openFromButton(openAccessInfo)} className="quiet-control flex w-full items-center justify-center gap-2 border border-app-border-subtle px-3 py-2 text-xs font-medium text-app-accent"><Info className="h-3.5 w-3.5" aria-hidden="true" />{t('access_copy.webdav_open')}</button>

            {!webDavSettings.supported ? (
                <div className="rounded-lg border border-amber-500/20 bg-amber-500/5 p-4 text-sm text-amber-300">
                    {t('settings.webdav_mobile_unavailable')}
                </div>
            ) : (
                <>
                    <div className="flex items-center justify-between rounded-lg bg-telegram-hover/50 p-3">
                        <div className="flex items-center gap-2">
                            <div className={`h-2.5 w-2.5 rounded-full ${
                                webDavSettings.running
                                    ? 'bg-green-400 shadow-[0_0_6px_rgba(74,222,128,0.5)]'
                                    : webDavSettings.enabled
                                        ? 'animate-pulse bg-amber-400'
                                        : 'bg-gray-500'
                            }`} />
                            <div>
                                <p className="text-sm font-medium text-telegram-text">{t('settings.enable_webdav')}</p>
                                <p className="text-xs text-telegram-subtext">
                                    {webDavSettings.running
                                        ? t('settings.api_running', { port: webDavSettings.port })
                                        : t('settings.webdav_stopped')}
                                </p>
                            </div>
                        </div>
                        <button
                            type="button"
                            role="switch"
                            aria-checked={webDavSettings.enabled}
                            onClick={handleWebDavToggle}
                            disabled={webDavLoading || webDavGenerating}
                            aria-label={t('settings.enable_webdav')}
                            className={`relative h-6 w-11 rounded-full transition-colors duration-200 ${webDavSettings.enabled ? 'bg-telegram-primary' : 'bg-telegram-border'} disabled:opacity-50`}
                        >
                            <span className={`absolute start-0.5 top-0.5 h-5 w-5 rounded-full bg-white shadow transition-transform duration-200 ${webDavSettings.enabled ? 'translate-x-5 rtl:-translate-x-5' : 'translate-x-0'}`} />
                        </button>
                    </div>

                    <div className="flex items-center justify-between rounded-lg bg-telegram-hover/50 p-3">
                        <div>
                            <p className="text-sm font-medium text-telegram-text">{t('common.port')}</p>
                            <p className="text-xs text-telegram-subtext">{t('settings.webdav_port_desc')}</p>
                        </div>
                        <input
                            type="number"
                            inputMode="numeric"
                            min="1024"
                            max="65535"
                            value={webDavPort}
                            onChange={event => setWebDavPort(event.target.value)}
                            onBlur={handleWebDavPortApply}
                            onKeyDown={event => {
                                if (event.key === 'Enter') {
                                    event.currentTarget.blur();
                                }
                            }}
                            disabled={webDavLoading || webDavGenerating}
                            aria-label={t('common.port')}
                            className="w-24 rounded-md border border-telegram-border bg-telegram-bg px-2 py-1.5 text-center font-mono text-sm text-telegram-text outline-none transition focus:border-telegram-primary/50 disabled:opacity-50"
                        />
                    </div>

                    <div className="flex items-center justify-between rounded-lg bg-telegram-hover/50 p-3">
                        <div className="max-w-[75%]">
                            <p className="text-sm font-medium text-telegram-text">{t('settings.webdav_allow_changes')}</p>
                            <p className="text-xs text-telegram-subtext">{t('settings.webdav_allow_changes_desc')}</p>
                        </div>
                        <button
                            type="button"
                            role="switch"
                            aria-checked={webDavSettings.write_enabled}
                            onClick={handleWebDavWriteToggle}
                            disabled={webDavLoading || webDavGenerating}
                            aria-label={t('settings.webdav_allow_changes')}
                            className={`relative h-6 w-11 shrink-0 rounded-full transition-colors duration-200 ${webDavSettings.write_enabled ? 'bg-telegram-primary' : 'bg-telegram-border'} disabled:opacity-50`}
                        >
                            <span className={`absolute start-0.5 top-0.5 h-5 w-5 rounded-full bg-white shadow transition-transform duration-200 ${webDavSettings.write_enabled ? 'translate-x-5 rtl:-translate-x-5' : 'translate-x-0'}`} />
                        </button>
                    </div>

                    <SettingsRow
                        title={t('settings.webdav_unlocked')}
                        description={t('settings.webdav_unlocked_help')}
                        control={<SettingsToggle
                            label={t('settings.webdav_unlocked')}
                            checked={webDavSettings.expose_unlocked_encrypted === true}
                            disabled={webDavLoading || webDavGenerating}
                            onChange={handleEncryptedAccess}
                        />}
                    />

                    <div className="space-y-3 rounded-lg bg-telegram-hover/50 p-3">
                        <div className="flex items-center justify-between gap-3">
                            <div className="flex min-w-0 items-center gap-2">
                                <Key className="h-4 w-4 shrink-0 text-telegram-subtext" />
                                <div className="min-w-0">
                                    <p className="text-sm font-medium text-telegram-text">{t('settings.webdav_connection_link')}</p>
                                    <p className="text-xs text-telegram-subtext">
                                        {webDavSettings.token_set
                                            ? t('settings.webdav_link_configured')
                                            : t('settings.webdav_link_unset')}
                                    </p>
                                </div>
                            </div>
                            <button
                                onClick={() => void generateWebDavLink(true)}
                                disabled={webDavLoading || webDavGenerating}
                                className="flex shrink-0 items-center gap-1.5 rounded-lg bg-telegram-primary/10 px-3 py-1.5 text-xs font-medium text-telegram-text transition-colors hover:bg-telegram-primary/20 disabled:opacity-50"
                            >
                                <RefreshCw className={`h-3 w-3 ${webDavGenerating ? 'animate-spin' : ''}`} />
                                {webDavSettings.token_set ? t('settings.regenerate') : t('settings.generate')}
                            </button>
                        </div>

                        {generatedWebDavUrl && (
                            <div className="rounded-lg border border-yellow-500/20 bg-telegram-bg p-2.5">
                                <p className="mb-1.5 text-[10px] font-semibold uppercase tracking-wider text-yellow-400/80">
                                    {t('settings.webdav_copy_alert')}
                                </p>
                                <div className="flex items-center gap-2">
                                    <code className="min-w-0 flex-1 select-all overflow-x-auto rounded bg-telegram-hover px-2 py-1.5 font-mono text-xs text-telegram-text">
                                        {generatedWebDavUrl}
                                    </code>
                                    <button
                                        onClick={handleCopyWebDavUrl}
                                        className="shrink-0 rounded-md p-1.5 text-telegram-subtext transition hover:bg-telegram-hover hover:text-telegram-text"
                                        title={t('settings.webdav_connection_link')}
                                    >
                                        {webDavUrlCopied
                                            ? <Check className="h-4 w-4 text-green-400" />
                                            : <Copy className="h-4 w-4" />}
                                    </button>
                                </div>
                            </div>
                        )}
                    </div>

                    <div className="flex items-center gap-2 text-[11px] text-telegram-subtext">
                        {(webDavLoading || webDavGenerating) && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
                        <span>{webDavSettings.write_enabled ? t('settings.webdav_changes_enabled') : t('settings.webdav_read_only')}</span>
                    </div>

                    {webDavSettings.last_error && (
                        <div className="rounded-lg border border-red-500/20 bg-red-500/5 p-3">
                            <p className="text-xs font-medium text-red-300">{t('settings.webdav_last_error')}</p>
                            <p className="mt-1 break-words font-mono text-[11px] text-red-300/80">{webDavSettings.last_error}</p>
                        </div>
                    )}
                </>
            )}
        </section>
    );
}
