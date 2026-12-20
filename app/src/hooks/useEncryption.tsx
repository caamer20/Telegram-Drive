import i18n from '../i18n';
import { useState, useRef, useEffect, useCallback, createContext, useContext, ReactNode } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { type as osType } from '@tauri-apps/plugin-os';
import { listen } from '@tauri-apps/api/event';
import { useSettings } from '../context/SettingsContext';
import { useVaultActivity } from './useVaultActivity';
import type {
    EncryptionCapabilities,
    EncryptionCapabilityState,
    EncryptionSettings,
    VaultStatus,
    FileEncryptionInfo,
    CryptoInventory,
    RecoveryImportOptions,
    RecoveryVerification,
} from '../types';

interface EncryptionContextType {
    capabilities: EncryptionCapabilities | null;
    settings: EncryptionSettings | null;
    vaultStatus: VaultStatus | null;
    vaultRevision: number;
    inventory: CryptoInventory | null;
    capabilityState: EncryptionCapabilityState;
    capabilityError: string | null;
    isLoaded: boolean;
    refreshCapabilities: () => Promise<void>;
    refreshVaultStatus: () => Promise<void>;
    refreshInventory: () => Promise<void>;
    unlockVault: (passphrase: string) => Promise<number>;
    lockVault: () => Promise<void>;
    createVault: (passphrase: string) => Promise<void>;
    changeVaultPassphrase: (currentPassphrase: string, newPassphrase: string) => Promise<void>;
    getFileEncryptionInfo: (messageId: number, folderId: number | null) => Promise<FileEncryptionInfo>;
    generateRecoveryKey: () => Promise<string>;
    exportRecovery: (recoveryPassphrase: string) => Promise<string>;
    /** Proves a bundle can restore the unlocked vault. Changes nothing. */
    verifyRecovery: (bundle: string, recoveryPassphrase: string) => Promise<RecoveryVerification>;
    importRecovery: (bundle: string, recoveryPassphrase: string, options?: RecoveryImportOptions) => Promise<void>;
}

const EncryptionContext = createContext<EncryptionContextType | undefined>(undefined);

export function EncryptionProvider({ children }: { children: ReactNode }) {
    const { settings: appSettings, isLoaded: appSettingsLoaded } = useSettings();
    const [capabilities, setCapabilities] = useState<EncryptionCapabilities | null>(null);
    const [settings, setSettings] = useState<EncryptionSettings | null>(null);
    const [vaultRevision, setVaultRevision] = useState(0);
    const [vaultStatus, setVaultStatus] = useState<VaultStatus | null>(null);
    const [inventory, setInventory] = useState<CryptoInventory | null>(null);
    const [capabilityState, setCapabilityState] = useState<EncryptionCapabilityState>('loading');
    const [capabilityError, setCapabilityError] = useState<string | null>(null);
    const [isLoaded, setIsLoaded] = useState(false);
    useVaultActivity(vaultStatus?.is_unlocked === true);

    const refreshCapabilities = useCallback(async () => {
        setCapabilityState('loading');
        setCapabilityError(null);
        try {
            const caps = await invoke<EncryptionCapabilities>('cmd_get_encryption_capabilities');
            if (caps.contract_version !== 2) {
                throw new Error(i18n.t('protection_labels.contract_error', { version: String(caps.contract_version) }));
            }
            setCapabilities(caps);
            setCapabilityState(
                caps.availability === 'ready'
                    ? 'ready'
                    : caps.availability === 'blocked'
                      ? 'blocked'
                      : caps.availability === 'disabled'
                        ? 'disabled'
                        : 'blocked',
            );
        } catch (error) {
            setCapabilities(null);
            setCapabilityError(String(error));
            setCapabilityState('error');
        }
    }, []);

    const statusRequest = useRef(0);
    const refreshVaultStatus = useCallback(async () => {
        const request = ++statusRequest.current;
        try {
            const status = await invoke<VaultStatus>('cmd_get_vault_status');
            if (statusRequest.current === request) setVaultStatus(status);
        } catch {
            if (statusRequest.current === request) setVaultStatus(null);
        }
    }, []);

    const inventoryRequest = useRef(0);
    const refreshInventory = useCallback(async () => {
        const request = ++inventoryRequest.current;
        try {
            const next = await invoke<CryptoInventory>('cmd_get_crypto_inventory');
            if (inventoryRequest.current === request) setInventory(next);
        } catch {
            if (inventoryRequest.current === request) setInventory(null);
        }
    }, []);

    useEffect(() => {
        const load = async () => {
            await Promise.all([
                refreshCapabilities(),
                refreshVaultStatus(),
                refreshInventory(),
                invoke<EncryptionSettings>('cmd_get_encryption_settings').then(setSettings).catch(() => {}),
            ]);
            setIsLoaded(true);
        };
        load();
    }, [refreshCapabilities, refreshInventory, refreshVaultStatus]);

    useEffect(() => {
        if (!appSettingsLoaded) return;
        const effectiveSettings: EncryptionSettings = {
            default_mode: appSettings.encryptionDefaultMode,
            protect_metadata: appSettings.encryptionProtectMetadata,
            auto_lock_minutes: appSettings.encryptionAutoLockMinutes,
            lock_on_sleep: appSettings.encryptionLockOnSleep,
            temp_policy: appSettings.encryptionTempPolicy,
            remember_device: false,
        };
        invoke<EncryptionSettings>('cmd_update_encryption_settings', { settings: effectiveSettings })
            .then(setSettings)
            .catch(error => {
                setCapabilityError(previous => previous ?? i18n.t('protection_labels.settings_rejected', { error: String(error) }));
            });
    }, [
        appSettings.encryptionAutoLockMinutes,
        appSettings.encryptionDefaultMode,
        appSettings.encryptionLockOnSleep,
        appSettings.encryptionProtectMetadata,
        appSettings.encryptionTempPolicy,
        appSettingsLoaded,
    ]);

    useEffect(() => {
        if (!appSettingsLoaded) return;
        let mobile = false;
        try {
            const platform = osType();
            mobile = platform === 'android' || platform === 'ios';
        } catch {
            // Browser previews have no native sleep lifecycle.
            return;
        }
        if (!mobile) {
            void invoke('cmd_set_desktop_lock_on_sleep', {
                enabled: appSettings.encryptionLockOnSleep,
            }).catch(() => {});
            return;
        }
        if (!appSettings.encryptionLockOnSleep) return;
        const handleVisibility = () => {
            if (document.visibilityState === 'hidden') {
                void invoke('cmd_lock_vault').catch(() => {});
            }
        };
        document.addEventListener('visibilitychange', handleVisibility);
        return () => document.removeEventListener('visibilitychange', handleVisibility);
    }, [appSettings.encryptionLockOnSleep, appSettingsLoaded]);

    useEffect(() => {
        let cancelled = false;
        const listeners = ['vault-locked', 'vault-unlocked', 'account-switched'].map(event => listen(event, () => {
            if (cancelled) return;
            setVaultRevision(previous => previous + 1);
            setVaultStatus(null);
            setInventory(null);
            void refreshVaultStatus();
            void refreshInventory();
        }));
        return () => {
            cancelled = true;
            listeners.forEach(listener => void listener.then(stop => stop()).catch(() => {}));
        };
    }, [refreshVaultStatus, refreshInventory]);

    const unlockVault = useCallback(async (passphrase: string): Promise<number> => {
        const sessionId = await invoke<number>('cmd_unlock_vault', { passphrase });
        await refreshVaultStatus();
        return sessionId;
    }, [refreshVaultStatus]);

    const lockVault = useCallback(async () => {
        await invoke('cmd_lock_vault');
        await refreshVaultStatus();
    }, [refreshVaultStatus]);

    const createVault = useCallback(async (passphrase: string) => {
        await invoke('cmd_create_vault', { passphrase });
        await refreshVaultStatus();
    }, [refreshVaultStatus]);

    const changeVaultPassphrase = useCallback(async (currentPassphrase: string, newPassphrase: string) => {
        await invoke('cmd_change_vault_passphrase', { currentPassphrase, newPassphrase });
        await refreshVaultStatus();
    }, [refreshVaultStatus]);

    const getFileEncryptionInfo = useCallback(async (
        messageId: number,
        folderId: number | null,
    ): Promise<FileEncryptionInfo> => {
        return await invoke<FileEncryptionInfo>('cmd_get_file_encryption_info', {
            messageId,
            folderId,
        });
    }, []);

    const generateRecoveryKey = useCallback(async (): Promise<string> => {
        return await invoke<string>('cmd_generate_recovery_key');
    }, []);

    const exportRecovery = useCallback(async (recoveryPassphrase: string): Promise<string> => {
        return await invoke<string>('cmd_export_vault_recovery', {
            recoveryPassphrase,
        });
    }, []);

    const verifyRecovery = useCallback(async (
        bundle: string,
        recoveryPassphrase: string,
    ): Promise<RecoveryVerification> => {
        return await invoke<RecoveryVerification>('cmd_verify_vault_recovery', {
            bundleBase64: bundle,
            recoveryPassphrase,
        });
    }, []);

    const importRecovery = useCallback(async (
        bundle: string,
        recoveryPassphrase: string,
        options: RecoveryImportOptions = {},
    ): Promise<void> => {
        await invoke('cmd_import_vault_recovery', {
            bundleBase64: bundle,
            recoveryPassphrase,
            vaultPassphrase: options.vaultPassphrase || null,
            replaceExisting: true,
            allowKeyReplacement: options.allowKeyReplacement === true,
        });
        await refreshVaultStatus();
    }, [refreshVaultStatus]);

    const contextValue: EncryptionContextType = {
        capabilities,
        settings,
        vaultStatus,
        vaultRevision,
        inventory,
        capabilityState,
        capabilityError,
        isLoaded,
        refreshCapabilities,
        refreshVaultStatus,
        refreshInventory,
        unlockVault,
        lockVault,
        createVault,
        changeVaultPassphrase,
        getFileEncryptionInfo,
        generateRecoveryKey,
        exportRecovery,
        verifyRecovery,
        importRecovery,
    };

    return (
        <EncryptionContext.Provider value={contextValue}>
            {children}
        </EncryptionContext.Provider>
    );
}

export function useEncryption() {
    const ctx = useContext(EncryptionContext);
    if (!ctx) {
        throw new Error('useEncryption must be used within an EncryptionProvider');
    }
    return ctx;
}
