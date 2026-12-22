import { Files, Link2 } from 'lucide-react';
import { useTranslation } from 'react-i18next';

interface Props {
    links: boolean;
    onChange: (links: boolean) => void;
}

export function SavedMessagesTabs({ links, onChange }: Props) {
    const { t } = useTranslation();
    return (
        <div role="tablist" aria-label={t('common.saved_messages')}
            className="me-3 -mb-2 flex min-w-0 gap-4 self-stretch"
            onKeyDown={event => {
                event.stopPropagation();
                if (!['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(event.key)) return;
                event.preventDefault();
                const next = event.key === 'Home' ? false : event.key === 'End' ? true : !links;
                event.currentTarget.querySelectorAll<HTMLButtonElement>('[role="tab"]')[Number(next)].focus();
                onChange(next);
            }}>
            {([['files', Files, t('common.files')], ['links', Link2, t('saved_links.tab')]] as const).map(([id, Icon, label]) => {
                const selected = links === (id === 'links');
                return (
                    <button key={id} type="button" role="tab" id={`saved-${id}-tab`}
                        tabIndex={selected ? 0 : -1} aria-selected={selected} aria-controls={`saved-${id}-panel`}
                        onClick={() => onChange(id === 'links')}
                        className={`flex min-h-10 min-w-0 items-center gap-1.5 border-b-2 px-1 pb-1.5 text-ui font-semibold ${selected
                            ? 'border-app-accent text-app-accent' : 'border-transparent text-app-text-secondary hover:text-app-text'}`}>
                        <Icon aria-hidden="true" className="h-4 w-4 shrink-0" /><span className="truncate">{label}</span>
                    </button>
                );
            })}
        </div>
    );
}
