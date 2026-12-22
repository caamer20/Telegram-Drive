import type { ReactNode } from 'react';
import type { TelegramFile } from '../../../types';

// The virtual rows and the sortable header share a single set of column widths.
export const fileListColumns = 'grid grid-cols-[3rem_minmax(0,1fr)_4rem] items-center gap-3 px-1 md:grid-cols-[3rem_minmax(0,1fr)_6rem_8rem_4rem]';

interface FileListItemProps {
    file: TelegramFile;
    name: string;
    size: string;
    date: string;
    art: ReactNode;
    badges: ReactNode;
    actions: ReactNode;
}

export function FileListItem({ file, name, size, date, art, badges, actions }: FileListItemProps) {
    return (
        <>
            <div className="relative flex h-10 items-center justify-center overflow-hidden rounded-control bg-app-surface">
                {art}
            </div>
            <div className="min-w-0">
                <div className="truncate text-ui font-semibold text-app-text">
                    <bdi dir="auto" title={name}>{name}</bdi>
                </div>
                <div className="flex items-center gap-2 overflow-hidden whitespace-nowrap text-metadata text-app-text-secondary">
                    <span className="md:hidden">{size}</span>
                    {badges}
                </div>
            </div>
            <div className="hidden truncate text-end text-metadata text-app-text-secondary md:block">{size}</div>
            <div className="hidden truncate text-end text-metadata tabular-nums text-app-text-secondary md:block" title={file.created_at}>{date || '—'}</div>
            <div className="flex items-center justify-end gap-1">{actions}</div>
        </>
    );
}
