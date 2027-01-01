type TabEvent = Pick<KeyboardEvent, 'key' | 'code' | 'shiftKey' | 'altKey' | 'ctrlKey' | 'metaKey'>;

export function isTabKey(event: TabEvent): boolean {
    // WebKitGTK can report ISO_Left_Tab as an unidentified key with the Tab code.
    return event.key === 'Tab' || (
        event.key === 'Unidentified' && event.code === 'Tab' && event.shiftKey
        && !event.altKey && !event.ctrlKey && !event.metaKey
    );
}
