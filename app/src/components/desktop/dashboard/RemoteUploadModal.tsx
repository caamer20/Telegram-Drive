import { uploadDestinationLabel } from '../../../utils/displayName';
import React, { useRef, useState } from 'react';
import { X, Globe, ChevronDown } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { TelegramFolder } from '../../../types';
import { toast } from 'sonner';
import { useModalFocus } from '../../../hooks/useModalFocus';

interface RemoteUploadModalProps {
    isOpen: boolean;
    requireDestination?: boolean;
    onClose: () => void;
    folders: TelegramFolder[];
    onUpload: (url: string, folderId: number | null) => void;
}

export function RemoteUploadModal({ isOpen, onClose, folders, onUpload, requireDestination }: RemoteUploadModalProps) {
    const [url, setUrl] = useState('');
    const [folderId, setFolderId] = useState<number | null | undefined>(requireDestination ? undefined : null);
    const { t } = useTranslation();
    const panelRef = useRef<HTMLFormElement>(null);
    useModalFocus(panelRef, onClose, isOpen);

    if (!isOpen) return null;

    const handleSubmit = (e: React.FormEvent) => {
        e.preventDefault();
        if (!url.trim()) {
            toast.error(t('files.please_enter_url'));
            return;
        }
        if (!url.startsWith('http://') && !url.startsWith('https://')) {
            toast.error(t('files.url_must_start'));
            return;
        }
        if (folderId === undefined || (folderId !== null && !folders.some(folder => folder.id === folderId))) return;
        onUpload(url.trim(), folderId);
        setUrl('');
        setFolderId(null);
        onClose();
    };

    return (
        <div className="fixed inset-0 z-[200] flex items-center justify-center bg-app-overlay p-4 backdrop-blur-sm" onClick={onClose}>
            <form
                ref={panelRef}
                role="dialog"
                aria-modal="true"
                aria-labelledby="remote-upload-title"
                tabIndex={-1}
                onSubmit={handleSubmit}
                className="quiet-raised flex w-[min(440px,calc(100vw-2rem))] flex-col overflow-hidden animate-in fade-in zoom-in-95 duration-150"
                onClick={e => e.stopPropagation()}
            >
                <div className="flex items-center justify-between border-b border-app-border-subtle p-4">
                    <h3 id="remote-upload-title" className="text-telegram-text font-medium flex items-center gap-2">
                        <Globe className="w-5 h-5 text-telegram-primary" />
                        {t('files.remote_upload_url')}
                    </h3>
                    <button type="button" onClick={onClose} aria-label={t('common.close')} className="text-telegram-subtext hover:text-telegram-text transition-colors">
                        <X className="w-5 h-5" />
                    </button>
                </div>

                <div className="p-4 space-y-4">
                    <div className="space-y-1">
                        <label className="text-xs text-telegram-subtext font-medium">{t('files.remote_file_url')}</label>
                        <input
                            type="text"
                            placeholder="https://example.com/file.zip"
                            value={url}
                            onChange={e => setUrl(e.target.value)}
                            className="quiet-control w-full border border-app-border bg-app-surface-sunken/50 px-3 py-2 text-sm text-app-text outline-none placeholder:text-app-text-tertiary focus:border-app-accent/60"
                            autoFocus
                        />
                    </div>

                    <div className="space-y-1">
                        <label className="text-xs text-telegram-subtext font-medium">{t('files.destination_folder')}</label>
                        <div className="relative">
                            <select
                                aria-label={t('files.destination_folder')}
                                value={folderId === undefined ? 'choose' : folderId === null ? '' : folderId}
                                onChange={e => setFolderId(e.target.value === '' ? null : Number(e.target.value))}
                                className="appearance-none w-full bg-telegram-bg border border-telegram-border rounded-md pl-3 pr-8 py-1.5 text-sm text-telegram-text focus:outline-none focus:border-telegram-primary/50 transition cursor-pointer"
                            >
                                {requireDestination && <option disabled value="choose">{t('v5.chooseFolder')}</option>}
                                <option value="">{t('common.saved_messages')}</option>
                                {folders.map(folder => (
                                    <option key={folder.id} value={folder.id}>
                                        {uploadDestinationLabel(folder, t('settings.public'))}
                                    </option>
                                ))}
                            </select>
                            <ChevronDown className="w-4 h-4 text-telegram-subtext absolute right-2.5 top-1/2 -translate-y-1/2 pointer-events-none" />
                        </div>
                    </div>
                </div>

                <div className="flex justify-end gap-3 border-t border-app-border-subtle bg-app-surface-sunken/20 p-4">
                    <button
                        type="button"
                        onClick={onClose}
                        className="px-4 py-2 rounded-lg border border-telegram-border hover:bg-telegram-hover text-telegram-text text-sm font-medium transition-all"
                    >
                        {t('common.cancel')}
                    </button>
                    <button
                        type="submit" disabled={folderId === undefined}
                        className="px-4 py-2 rounded-lg bg-telegram-primary hover:bg-telegram-primary/95 text-white text-sm font-medium transition-all shadow-md"
                    >
                        {t('files.start_upload')}
                    </button>
                </div>
            </form>
        </div>
    );
}
