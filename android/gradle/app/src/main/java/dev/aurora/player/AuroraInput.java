package dev.aurora.player;

import android.app.Activity;
import android.text.Editable;
import android.text.InputType;
import android.text.Selection;
import android.text.TextWatcher;
import android.view.KeyEvent;
import android.view.ViewGroup;
import android.view.inputmethod.BaseInputConnection;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;
import android.view.inputmethod.InputConnectionWrapper;
import android.view.inputmethod.InputMethodManager;
import android.widget.EditText;

/**
 * Campo invisível que recebe o teclado virtual e repassa o texto ao gpui
 * ({@code gpui_mobile::android::host::ime_event}).
 *
 * Adaptado do {@code InputProxy} do {@code GpuiInputActivity} do gpui-mobile
 * (https://github.com/itsbalamurali/gpui-mobile, Apache-2.0): lá ele vive dentro de uma
 * NativeActivity, e a {@link AuroraActivity} é uma Activity comum (entrada host-driven).
 */
final class AuroraInput extends EditText {
    private long session;
    private int depth;
    private boolean marked;

    private AuroraInput(Activity activity) {
        super(activity);
        addTextChangedListener(new TextWatcher() {
            public void beforeTextChanged(CharSequence s, int start, int count, int after) {}
            public void onTextChanged(CharSequence s, int start, int before, int count) {}
            public void afterTextChanged(Editable text) {
                // Teclados físicos editam o campo direto, fora do InputConnection. As mudanças
                // do teclado virtual são agrupadas pela profundidade abaixo.
                if (depth == 0) { depth++; endEdit(); }
            }
        });
    }

    // ───────────── chamados pelo Rust (gpuiShowKeyboard e cia., via AuroraActivity) ─────────────

    static AuroraInput show(Activity activity, AuroraInput input, int keyboardType, long session) {
        if (input == null) {
            input = new AuroraInput(activity);
            input.setAlpha(0f);
            input.setPadding(0, 0, 0, 0);
            activity.addContentView(input, new ViewGroup.LayoutParams(1, 1));
        }
        input.reset(session);
        int type = InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_MULTI_LINE;
        switch (keyboardType) {
            case 1: type = InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_EMAIL_ADDRESS; break;
            case 2: type = InputType.TYPE_CLASS_PHONE; break;
            case 3: type = InputType.TYPE_CLASS_NUMBER; break;
            case 4: type = InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI; break;
            case 5: type = InputType.TYPE_CLASS_NUMBER | InputType.TYPE_NUMBER_FLAG_DECIMAL; break;
        }
        input.setInputType(type);
        input.setImeOptions(EditorInfo.IME_FLAG_NO_EXTRACT_UI);
        input.requestFocus();
        InputMethodManager imm = input.imm();
        imm.restartInput(input);
        imm.showSoftInput(input, InputMethodManager.SHOW_IMPLICIT);
        return input;
    }

    void hide(long nextSession) {
        reset(nextSession);
        imm().hideSoftInputFromWindow(getWindowToken(), 0);
        clearFocus();
    }

    void resetComposition(long nextSession) {
        reset(nextSession);
        imm().restartInput(this);
    }

    private InputMethodManager imm() {
        return (InputMethodManager) getContext().getSystemService(Activity.INPUT_METHOD_SERVICE);
    }

    // ───────────── encaminhamento ─────────────

    @Override public boolean onKeyDown(int code, KeyEvent event) {
        if (code == KeyEvent.KEYCODE_DEL && getText().length() == 0 && !marked) {
            nativeIme(session, 3, "", 1, 0);
            return true;
        }
        return super.onKeyDown(code, event);
    }

    private void reset(long nextSession) {
        depth++;
        getText().clear();
        marked = false;
        session = nextSession;
        depth = 0;
    }

    private void endEdit() {
        if (--depth != 0) return;
        Editable text = getText();
        boolean composing = BaseInputConnection.getComposingSpanStart(text) >= 0;
        if (composing || marked || text.length() > 0) {
            nativeIme(session, composing ? 0 : 1, text.toString(),
                    Math.max(0, Selection.getSelectionStart(text)),
                    Math.max(0, Selection.getSelectionEnd(text)));
            marked = composing;
            if (!composing) {
                depth++;
                text.clear();
                depth--;
            }
        }
    }

    @Override public boolean onKeyPreIme(int code, KeyEvent event) {
        if (code == KeyEvent.KEYCODE_BACK && event.getAction() == KeyEvent.ACTION_UP) {
            nativeIme(session, 4, "", 0, 0);
        }
        return super.onKeyPreIme(code, event);
    }

    @Override public InputConnection onCreateInputConnection(EditorInfo info) {
        InputConnection connection = super.onCreateInputConnection(info);
        if (connection == null) return null;
        final long connectionSession = session;
        return new InputConnectionWrapper(connection, false) {
            @Override public boolean beginBatchEdit() {
                if (connectionSession != session) return false;
                depth++;
                return super.beginBatchEdit();
            }
            @Override public boolean endBatchEdit() {
                if (connectionSession != session) return false;
                boolean result = super.endBatchEdit();
                if (depth > 0) endEdit();
                return result;
            }
            @Override public boolean setComposingText(CharSequence text, int cursor) {
                if (connectionSession != session) return false;
                depth++;
                try { return super.setComposingText(text, cursor); }
                finally { endEdit(); }
            }
            @Override public boolean setComposingRegion(int start, int end) {
                if (connectionSession != session) return false;
                depth++;
                try { return super.setComposingRegion(start, end); }
                finally { endEdit(); }
            }
            @Override public boolean finishComposingText() {
                if (connectionSession != session) return false;
                depth++;
                try { return super.finishComposingText(); }
                finally { endEdit(); }
            }
            @Override public boolean commitText(CharSequence text, int cursor) {
                if (connectionSession != session) return false;
                depth++;
                try { return super.commitText(text, cursor); }
                finally { endEdit(); }
            }
            @Override public boolean setSelection(int start, int end) {
                if (connectionSession != session) return false;
                depth++;
                try { return super.setSelection(start, end); }
                finally { endEdit(); }
            }
            @Override public boolean deleteSurroundingText(int before, int after) {
                if (connectionSession != session) return false;
                if (getText().length() == 0 && !marked) {
                    nativeIme(session, 2, "", before, after);
                    return true;
                }
                depth++;
                try { return super.deleteSurroundingText(before, after); }
                finally { endEdit(); }
            }
            @Override public boolean deleteSurroundingTextInCodePoints(int before, int after) {
                if (connectionSession != session) return false;
                if (getText().length() == 0 && !marked) {
                    nativeIme(session, 3, "", before, after);
                    return true;
                }
                depth++;
                try { return super.deleteSurroundingTextInCodePoints(before, after); }
                finally { endEdit(); }
            }
            @Override public boolean sendKeyEvent(KeyEvent event) {
                if (connectionSession != session) return false;
                if (event.getKeyCode() == KeyEvent.KEYCODE_DEL) {
                    if (event.getAction() == KeyEvent.ACTION_DOWN) deleteSurroundingText(1, 0);
                    return true;
                }
                if (event.getKeyCode() == KeyEvent.KEYCODE_ENTER) {
                    if (event.getAction() == KeyEvent.ACTION_DOWN) commitText("\n", 1);
                    return true;
                }
                return super.sendKeyEvent(event);
            }
            @Override public boolean performEditorAction(int action) {
                if (connectionSession != session) return false;
                if (action == EditorInfo.IME_ACTION_DONE) {
                    finishComposingText();
                    nativeIme(session, 4, "", 0, 0);
                    return true;
                }
                return commitText("\n", 1);
            }
        };
    }

    private static native void nativeIme(long session, int kind, String text, int start, int end);
}
