import { useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { toast } from 'sonner';
import { useSettings } from '../../../../../context/SettingsContext';
import { useConfirm } from '../../../../../context/ConfirmContext';
import { useTranslation } from 'react-i18next';
import { useServiceStatus } from './useServiceStatus';

interface ApiSettings {
    enabled: boolean;
    port: number;
    key_set: boolean;
    running: boolean;
    last_error: string | null;
}

export function useApiSettingsTab() {
    const { t } = useTranslation();
    const { settings, updateSetting } = useSettings();
    const { confirm } = useConfirm();
    const {
        status: apiSettings, setStatus: setApiSettings, port: apiPort, setPort: setApiPort,
        loading: apiLoading, setSaving: setApiLoading, setGenerating, capture,
        credential: generatedKey, setCredential: setGeneratedKey,
    } = useServiceStatus<ApiSettings>('rest', {
        enabled: false, port: 8550, key_set: false, running: false, last_error: null,
    });
    const [keyCopied, setKeyCopied] = useState(false);

    const handleApiToggle = async () => {
        const current = capture();
        if (!apiSettings.enabled && !settings.restPermissionExplained) {
            const understood = await confirm({
                title: 'Before enabling REST access',
                message: 'The REST server opens a local automation endpoint on the port shown below. Anyone who can reach that address still needs the generated API key. Keep the key private, bind only to networks you trust, and disable the server when it is no longer needed.',
                confirmText: 'I understand — enable',
                variant: 'info',
            });
            if (!understood || !current()) return;
            updateSetting('restPermissionExplained', true);
        }
        setApiLoading(true);
        try {
            const port = parseInt(apiPort, 10);
            if (isNaN(port) || port < 1024 || port > 65535) {
                toast.error(t('settings.port_range_error'));
                setApiLoading(false);
                return;
            }
            const updatedSettings = await invoke<ApiSettings>('cmd_update_api_settings', {
                enabled: !apiSettings.enabled,
                port,
            });
            if (!current()) return;
            setApiSettings(updatedSettings);
            setApiPort(null);
            if (updatedSettings.last_error) {
                toast.error(updatedSettings.last_error);
            } else {
                toast.success(updatedSettings.enabled ? t('settings.api_server_started') : t('settings.api_server_stopped'));
            }
        } catch (e) {
            if (current()) toast.error(t('settings.api_update_failed', { error: e }));
        } finally {
            setApiLoading(false);
        }
    };

    const handlePortApply = async () => {
        const current = capture();
        const port = parseInt(apiPort, 10);
        if (isNaN(port) || port < 1024 || port > 65535) {
            toast.error(t('settings.port_range_error'));
            return;
        }
        if (port === apiSettings.port) return;
        setApiLoading(true);
        try {
            const updatedSettings = await invoke<ApiSettings>('cmd_update_api_settings', {
                enabled: apiSettings.enabled,
                port,
            });
            if (!current()) return;
            setApiSettings(updatedSettings);
            setApiPort(null);
            if (updatedSettings.last_error) {
                toast.error(updatedSettings.last_error);
            } else {
                toast.success(t('settings.api_port_updated', { port }));
            }
        } catch (e) {
            if (current()) toast.error(t('settings.api_port_update_failed', { error: e }));
        } finally {
            setApiLoading(false);
        }
    };

    const handleGenerateKey = async () => {
        const current = capture();
        const ok = await confirm({
            title: t('settings.generate_api_key_title'),
            message: apiSettings.key_set
                ? t('settings.regenerate_api_key_desc')
                : t('settings.generate_api_key_desc'),
            confirmText: apiSettings.key_set ? t('settings.regenerate') : t('settings.generate'),
            variant: apiSettings.key_set ? 'danger' : 'info',
        });
        if (!ok || !current()) return;
        setGenerating(true);
        try {
            const key = await invoke<string>('cmd_regenerate_api_key');
            if (!current()) return;
            setGeneratedKey(key);
            setKeyCopied(false);
            setApiSettings(prev => ({ ...prev, key_set: true }));
            toast.success(t('settings.api_key_generated'));
        } catch (e) {
            if (current()) toast.error(t('settings.api_key_generate_failed', { error: e }));
        } finally {
            setGenerating(false);
        }
    };

    const handleCopyKey = async () => {
        const current = capture();
        if (!generatedKey) return;
        try {
            await navigator.clipboard.writeText(generatedKey);
            if (!current()) return;
            setKeyCopied(true);
            setTimeout(() => setKeyCopied(false), 2000);
        } catch {
            if (current()) toast.error(t('settings.copy_clipboard_failed'));
        }
    };

    return {
        apiSettings, apiPort, setApiPort, apiLoading, generatedKey, keyCopied,
        handleApiToggle, handlePortApply, handleGenerateKey, handleCopyKey
    };
}
