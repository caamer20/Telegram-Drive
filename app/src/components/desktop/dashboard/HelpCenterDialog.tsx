import { useTranslation } from 'react-i18next';
import { useEffect, useId, useRef, useState } from 'react';
import { BookOpen, ExternalLink, FolderSearch, HardDrive, ArrowUpDown, X } from 'lucide-react';
import { open } from '@tauri-apps/plugin-shell';
import { useModalFocus } from '../../../hooks/useModalFocus';
import type { HelpTopic } from './HelpTip';

const topics = [
    { questionKey: 'help_topics.storage_question', answerKey: 'help_topics.storage_answer' },
    { questionKey: 'help_topics.limits_question', answerKey: 'help_topics.limits_answer' },
    { questionKey: 'help_topics.protection_question', answerKey: 'help_topics.protection_answer' },
    { questionKey: 'help_topics.sharing_question', answerKey: 'help_topics.sharing_answer' },
    { questionKey: 'help_topics.guest_question', answerKey: 'help_topics.guest_answer' },
];

interface Props {
    onClose: () => void;
    onResumeGuide?: () => void;
    topic?: HelpTopic;
    title?: string;
}

const action = 'quiet-control px-3 py-2 text-sm font-medium text-app-text';
const primary = 'quiet-control bg-app-accent px-4 py-2 text-sm font-semibold text-app-accent-contrast';
const tips: Record<HelpTopic, string> = {
    empty: 'v5Storage.tipEmpty',
    partial: 'v5Storage.tipPartial',
    paused: 'v5Storage.tipPaused',
    settings: 'v5Storage.tipSettings',
    offline: 'v5Storage.tipOffline',
    storage: 'v5Storage.tipStorage',
};

export function HelpCenterDialog({ onClose, onResumeGuide, topic, title }: Props) {
    const { t, i18n } = useTranslation();
    const panel = useRef<HTMLDivElement>(null);
    const start = useRef<HTMLButtonElement>(null);
    const heading = useRef<HTMLHeadingElement>(null);
    const titleId = useId();
    const [step, setStep] = useState<number | null>(null);
    const [allTopics, setAllTopics] = useState(false);
    useModalFocus(panel, onClose);

    // This orientation never reads or writes the account's first-file progress.
    const steps = [
        { title: t('v5.home'), icon: HardDrive,
            body: t('v5Storage.tourHome') },
        { title: t('v5Workspace.smart'), icon: FolderSearch,
            body: t('v5Storage.tourSmart') },
        { title: t('common.transfers'), icon: ArrowUpDown,
            body: t('v5Storage.tourJobs') },
    ];
    const tip = topic && !allTopics && i18n.exists(tips[topic]) ? t(tips[topic]) : null;
    const current = step !== null ? steps[step] : null;
    const returning = useRef(false);
    useEffect(() => {
        if (step !== null) heading.current?.focus();
        else if (returning.current) {
            returning.current = false;
            start.current?.focus();
        }
    }, [step, allTopics]);
    const overview = () => {
        returning.current = true;
        setAllTopics(true);
        setStep(null);
    };

    return <div className="fixed inset-0 z-[270] flex items-center justify-center bg-app-overlay p-4 backdrop-blur-sm"
        onMouseDown={event => { event.stopPropagation(); if (event.target === event.currentTarget) onClose(); }}
        onKeyDown={event => event.stopPropagation()} onClick={event => event.stopPropagation()}>
        <div ref={panel} role="dialog" aria-modal="true" aria-labelledby={titleId} tabIndex={-1}
            className="quiet-raised flex max-h-[85vh] w-[min(620px,calc(100vw-2rem))] flex-col overflow-hidden">
            <header className="flex items-center justify-between border-b border-app-border-subtle px-5 py-4">
                <h2 id={titleId} className="flex items-center gap-2 text-base font-semibold text-app-text">
                    <BookOpen className="h-5 w-5 text-app-accent" aria-hidden="true" />{tip ? title : t('ui_copy.help_faq')}
                </h2>
                <button type="button" onClick={onClose} className="quiet-control p-2 text-app-text-secondary"
                    aria-label={t('ui_copy.close_help')}><X className="h-4 w-4" /></button>
            </header>
            {tip ? <>
                <p className="overflow-y-auto p-5 text-sm leading-6 text-app-text">{tip}</p>
                <footer className="flex flex-wrap items-center justify-between gap-2 border-t border-app-border-subtle px-5 py-4">
                    <button type="button" onClick={overview} className={action}>{t('ui_copy.help_faq')}</button>
                    <button type="button" onClick={onClose} className={primary}>{t('workspace.back')}</button>
                </footer>
            </> : current && step !== null ? <>
                <section className="space-y-3 overflow-y-auto p-5 text-app-text">
                    <p className="text-xs font-semibold text-app-accent">
                        {t('drive_intro.progress', { current: step + 1, total: steps.length })}
                    </p>
                    <h3 ref={heading} tabIndex={-1} className="flex items-center gap-2 text-xl font-semibold">
                        <current.icon className="h-5 w-5 text-app-accent" aria-hidden="true" />{current.title}
                    </h3>
                    <p className="text-sm leading-6 text-app-text-secondary">{current.body}</p>
                </section>
                <footer className="flex flex-wrap items-center gap-2 border-t border-app-border-subtle px-5 py-4">
                    <button type="button" onClick={overview} className={action}>{t('v5Storage.skip')}</button>
                    <div className="ms-auto flex items-center gap-2">
                        {step > 0 && <button type="button" onClick={() => setStep(step - 1)} className={action}>{t('workspace.back')}</button>}
                        <button type="button" onClick={step === steps.length - 1 ? overview : () => setStep(step + 1)}
                            className={primary}>{step === steps.length - 1 ? t('ui_copy.finish') : t('workspace.next')}</button>
                    </div>
                </footer>
            </> : <>
                <div className="space-y-3 overflow-y-auto p-5">
                    <button type="button" ref={start} onClick={() => setStep(0)} className={primary}>
                        {t('v5Storage.tour')}
                    </button>
                    {topics.map(({ questionKey, answerKey }, index) => <details key={questionKey} open={index === 0} className="quiet-surface group p-4">
                        <summary className="cursor-pointer text-sm font-medium text-app-text">{t(questionKey)}</summary>
                        <p className="mt-3 text-xs leading-6 text-app-text-secondary">{t(answerKey)}</p>
                    </details>)}
                </div>
                <footer className="flex flex-wrap items-center justify-between gap-2 border-t border-app-border-subtle px-5 py-4">
                    <span className="text-xs text-app-text-secondary">{t('help_topics.more')}</span>
                    <div className="flex flex-wrap gap-2">
                        {onResumeGuide && <button type="button" onClick={onResumeGuide} className={action}>{t('first_file_guide.resume')}</button>}
                        <button type="button" onClick={() => void open('https://github.com/caamer20/Telegram-Drive/issues')}
                            className="quiet-control flex items-center gap-2 px-3 py-2 text-xs font-medium text-app-accent">
                            {t('help_topics.support')}<ExternalLink className="h-3.5 w-3.5" />
                        </button>
                    </div>
                </footer>
            </>}
        </div>
    </div>;
}
