import { useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { toast } from 'sonner';
import { useSettings } from '../../../../../context/SettingsContext';
import { useConfirm } from '../../../../../context/ConfirmContext';
import { useTranslation } from 'react-i18next';
import { useServiceStatus } from './useServiceStatus';

interface WebDavSettings {
    supported: boolean;
    enabled: boolean;
    port: number;
    write_enabled: boolean;
    expose_unlocked_encrypted?: boolean;
    token_set: boolean;
    running: boolean;
    last_error: string | null;
}

interface WebDavTokenResponse {
    token: string;
    url: string;
}

export function useWebDavSettingsTab() {
    const { t } = useTranslation();
    const { settings, updateSetting } = useSettings();
    const { confirm } = useConfirm();
    const {
        status: webDavSettings, setStatus: setWebDavSettings, port: webDavPort, setPort: setWebDavPort,
        loading: webDavLoading, setSaving: setWebDavLoading, generating: webDavGenerating,
        setGenerating: setWebDavGenerating, credential: generatedWebDavUrl,
        setCredential: setGeneratedWebDavUrl, capture,
    } = useServiceStatus<WebDavSettings>('webdav', {
        supported: true,
        enabled: false,
        port: 8551,
        write_enabled: false,
        expose_unlocked_encrypted: false,
        token_set: false,
        running: false,
        last_error: null,
    });
    const [webDavUrlCopied, setWebDavUrlCopied] = useState(false);

    const parseWebDavPort = () => {
        const port = Number.parseInt(webDavPort, 10);
        if (!Number.isInteger(port) || port < 1024 || port > 65535) {
            toast.error(t('settings.port_range_error'));
            return null;
        }
        return port;
    };

    const generateWebDavLink = async (askBeforeReplacing = true) => {
        const current = capture();
        if (askBeforeReplacing && webDavSettings.token_set) {
            const ok = await confirm({
                title: t('settings.webdav_regenerate_title'),
                message: t('settings.webdav_regenerate_desc'),
                confirmText: t('settings.regenerate'),
                variant: 'danger',
            });
            if (!ok || !current()) return null;
        }
        setWebDavGenerating(true);
        try {
            const generatedLink = await invoke<WebDavTokenResponse>('cmd_regenerate_webdav_token');
            if (!current()) return null;
            setGeneratedWebDavUrl(generatedLink.url);
            setWebDavUrlCopied(false);
            setWebDavSettings(previous => ({ ...previous, token_set: true }));
            toast.success(t('settings.webdav_link_generated'));
            return generatedLink;
        } catch (error) {
            if (current()) toast.error(t('settings.webdav_generate_failed', { error }));
            return null;
        } finally {
            setWebDavGenerating(false);
        }
    };

    const handleWebDavToggle = async () => {
        const current = capture();
        const port = parseWebDavPort();
        if (port === null || !webDavSettings.supported) return;
        if (!webDavSettings.enabled && !settings.webdavPermissionExplained) {
            const understood = await confirm({
                title: 'Before enabling WebDAV access',
                message: 'WebDAV lets Finder and file managers browse your Telegram Drive through the complete token URL. The token is the credential: Guest or anonymous login has no access. Read-only mode is safest; enabling changes also permits uploads, moves, renames, and deletes.',
                confirmText: 'I understand — enable',
                variant: 'info',
            });
            if (!understood || !current()) return;
            updateSetting('webdavPermissionExplained', true);
        }
        setWebDavLoading(true);
        try {
            if (!webDavSettings.enabled && !webDavSettings.token_set) {
                const generated = await generateWebDavLink(false);
                if (!generated || !current()) return;
            }
            const updatedSettings = await invoke<WebDavSettings>('cmd_update_webdav_settings', {
                enabled: !webDavSettings.enabled,
                port,
                writeEnabled: webDavSettings.write_enabled,
            });
            if (!current()) return;
            setWebDavSettings(updatedSettings);
            setWebDavPort(null);
            if (updatedSettings.last_error) {
                toast.error(updatedSettings.last_error);
            } else {
                toast.success(updatedSettings.enabled ? t('settings.webdav_started') : t('settings.webdav_stopped_toast'));
            }
        } catch (error) {
            if (current()) toast.error(t('settings.webdav_update_failed', { error }));
        } finally {
            setWebDavLoading(false);
        }
    };

    const handleWebDavPortApply = async () => {
        const current = capture();
        const port = parseWebDavPort();
        if (port === null || port === webDavSettings.port || !webDavSettings.supported) return;
        setWebDavLoading(true);
        try {
            const updatedSettings = await invoke<WebDavSettings>('cmd_update_webdav_settings', {
                enabled: webDavSettings.enabled,
                port,
                writeEnabled: webDavSettings.write_enabled,
            });
            if (!current()) return;
            setWebDavSettings(updatedSettings);
            setWebDavPort(null);
            setGeneratedWebDavUrl(previous => {
                if (!previous) return previous;
                try {
                    const updated = new URL(previous);
                    updated.port = port.toString();
                    return updated.toString();
                } catch {
                    return previous;
                }
            });
            if (updatedSettings.last_error) {
                toast.error(updatedSettings.last_error);
            } else {
                toast.success(t('settings.webdav_port_updated', { port }));
            }
        } catch (error) {
            if (!current()) return;
            setWebDavPort(null);
            toast.error(t('settings.webdav_update_failed', { error }));
        } finally {
            setWebDavLoading(false);
        }
    };

    const handleWebDavWriteToggle = async () => {
        const current = capture();
        if (!webDavSettings.supported) return;
        const port = parseWebDavPort();
        if (port === null) return;
        const nextWriteEnabled = !webDavSettings.write_enabled;
        if (nextWriteEnabled) {
            const ok = await confirm({
                title: t('settings.webdav_enable_changes_title'),
                message: t('settings.webdav_enable_changes_confirm'),
                confirmText: t('common.confirm'),
                variant: 'danger',
            });
            if (!ok || !current()) return;
        }
        setWebDavLoading(true);
        try {
            const updatedSettings = await invoke<WebDavSettings>('cmd_update_webdav_settings', {
                enabled: webDavSettings.enabled,
                port,
                writeEnabled: nextWriteEnabled,
            });
            if (!current()) return;
            setWebDavSettings(updatedSettings);
            setWebDavPort(null);
            if (updatedSettings.last_error) {
                toast.error(updatedSettings.last_error);
            }
        } catch (error) {
            if (current()) toast.error(t('settings.webdav_update_failed', { error }));
        } finally {
            setWebDavLoading(false);
        }
    };

    // Only this action sends exposeUnlockedEncrypted. Other updates must
    // never re-enable exposure using a stale copy of the preference.
    const handleEncryptedAccess = async () => {
        const current = capture();
        if (!current() || webDavLoading || !webDavSettings.supported) return;
        const enable = webDavSettings.expose_unlocked_encrypted !== true;
        if (enable) {
            const accepted = await confirm({
                title: t('settings.webdav_unlocked'),
                message: t('settings.webdav_unlocked_help'),
                confirmText: t('common.confirm'),
                variant: 'danger',
            });
            if (!accepted || !current()) return;
        }
        setWebDavLoading(true);
        try {
            const updated = await invoke<WebDavSettings>('cmd_update_webdav_settings', {
                enabled: webDavSettings.enabled,
                port: webDavSettings.port,
                writeEnabled: webDavSettings.write_enabled,
                exposeUnlockedEncrypted: enable,
            });
            if (!current()) return;
            setWebDavSettings(updated);
            if (updated.last_error || (updated.expose_unlocked_encrypted === true) !== enable) {
                toast.error(t('common.operation_failed'));
            }
        } catch {
            if (current()) toast.error(t('common.operation_failed'));
        } finally {
            setWebDavLoading(false);
        }
    };

    const handleCopyWebDavUrl = async () => {
        const current = capture();
        if (!generatedWebDavUrl) return;
        try {
            await navigator.clipboard.writeText(generatedWebDavUrl);
            if (!current()) return;
            setWebDavUrlCopied(true);
            setTimeout(() => setWebDavUrlCopied(false), 2000);
        } catch {
            if (current()) toast.error(t('settings.copy_clipboard_failed'));
        }
    };

    return {
        webDavSettings, webDavPort, setWebDavPort, webDavLoading, webDavGenerating,
        generatedWebDavUrl, webDavUrlCopied, generateWebDavLink, handleWebDavToggle,
        handleWebDavPortApply, handleWebDavWriteToggle, handleEncryptedAccess, handleCopyWebDavUrl
    };
}
