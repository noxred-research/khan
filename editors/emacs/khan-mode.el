;;; khan-mode.el --- Khan mode and explicit Eglot buffer grants -*- lexical-binding: t; -*-

;; Compatibility boundary: GNU Emacs 30.2, bundled Eglot 1.17.30.
;; No external package, bootstrap, LSP transport, or project command runner.

(require 'cl-lib)
(require 'subr-x)
(require 'project)

(defgroup khan nil "Khan editing and memory-only analysis." :group 'languages)
(defcustom khan-lsp-command nil
  "Trusted absolute executable and explicit argv, for example (\"/opt/khan\" \"lsp\" \"--stdio\").
Set only in reviewed user configuration, never file or directory local variables."
  :type '(repeat string) :group 'khan :risky t)
(defcustom khan-lsp-root-uri nil
  "Explicit normalized ASCII file:/// root grant.  It grants no filesystem reads."
  :type '(choice (const nil) string) :group 'khan :risky t)
(defcustom khan-lsp-profile nil
  "Explicit session profile; changing it requires stop and a new start."
  :type '(choice (const nil) (const "legacy")
                 (const "row-effects-experiment-0")
                 (const "annotated-generics-experiment-0")) :group 'khan :risky t)

(defconst khan--profiles '("legacy" "row-effects-experiment-0" "annotated-generics-experiment-0"))
(defvar khan--generation 0)
(defvar-local khan--grant nil)
(defvar-local khan--project nil)
(defvar-local khan--server nil)
(defvar-local khan--pending nil)
(defvar-local khan-format-status nil)
(defvar-local khan-last-error nil)

(defvar khan-mode-syntax-table
  (let ((table (make-syntax-table)))
    (modify-syntax-entry ?# "< b" table)
    (modify-syntax-entry ?\n "> b" table)
    (modify-syntax-entry ?\r "> b" table)
    (modify-syntax-entry ?\" "\"" table)
    (modify-syntax-entry ?\\ "\\" table)
    (modify-syntax-entry ?{ "(}" table)
    (modify-syntax-entry ?} "){" table)
    (modify-syntax-entry ?\[ "(]" table)
    (modify-syntax-entry ?\] ")[" table)
    (modify-syntax-entry ?. "_" table)
    table))

(defconst khan--font-lock
  `((,(regexp-opt '("fn" "word" "module" "use" "as" "pub" "effects" "generic" "where" "infer"
                    "foreign" "const" "let" "if" "else" "loop" "while" "return" "in" "inout" "take" "read" "mut") 'symbols)
     . font-lock-keyword-face)
    (,(regexp-opt '("i64" "f64" "bool" "u8" "octets" "text" "Copy" "Drop") 'symbols)
     . font-lock-type-face)
    ("\\_<[0-9]+\\(?:\\.[0-9]+\\)?\\_>" . font-lock-constant-face)))

(defvar khan-mode-map
  (let ((map (make-sparse-keymap)))
    (define-key map (kbd "C-c C-f") #'khan-format-buffer)
    (define-key map [remap eglot-format-buffer] #'khan-format-buffer)
    map))

(defun khan-indent-line ()
  "Indent braces and brackets, ignoring strings and # comments."
  (interactive)
  (let* ((offset (- (point) (line-beginning-position)))
         (state (syntax-ppss (line-beginning-position)))
         (depth (car state)))
    (unless (nth 3 state)
      (when (save-excursion (back-to-indentation) (looking-at-p "[]})]"))
        (setq depth (1- depth)))
      (indent-line-to (* 4 (max 0 depth)))
      (when (> offset (current-indentation))
        (move-to-column offset)))))

(defun khan--project-find (_directory)
  "Only explicitly granted buffers belong to this Eglot project."
  khan--project)

(cl-defmethod project-root ((project (head khan-grant))) (nth 1 project))
(cl-defmethod project-name ((project (head khan-grant)))
  (format "Khan buffer grant %s" (nth 3 project)))
(cl-defmethod project-files ((_project (head khan-grant)) &optional _dirs)
  "No implicit directory discovery, even if another UI asks for project files."
  nil)
(cl-defmethod project-external-roots ((_project (head khan-grant))) nil)

(defun khan--deny-source-locals ()
  "Keep source-local execution and both autosave paths disabled in this buffer."
  (setq-local enable-local-variables nil)
  (setq-local enable-dir-local-variables nil)
  (setq-local enable-local-eval nil)
  (setq-local auto-save-visited-mode nil)
  (auto-save-mode -1))

;;;###autoload
(define-derived-mode khan-mode prog-mode "Khan"
  "Edit .kh sources without starting a compiler or requiring an LSP client.
Use `khan-lsp-start' for an explicit one-buffer memory-only grant."
  :syntax-table khan-mode-syntax-table
  (setq-local font-lock-defaults '(khan--font-lock))
  (setq-local indent-line-function #'khan-indent-line)
  (setq-local indent-tabs-mode nil)
  (setq-local tab-width 4)
  (setq-local comment-start "# ")
  (setq-local comment-end "")
  (khan--deny-source-locals)
  (add-hook 'project-find-functions #'khan--project-find nil t)
  ;; Eglot adds teardown hooks at depth 0. Its shutdown request flushes the
  ;; current buffer's tracker, so stop while that tracker still belongs to it.
  (add-hook 'kill-buffer-hook #'khan-lsp-stop -90 t)
  (add-hook 'change-major-mode-hook #'khan-lsp-stop -90 t))

;;;###autoload
(add-to-list 'auto-mode-alist '("\\.kh\\'" . khan-mode))

(defun khan--source-file-p (filename)
  "Select only the explicitly registered, case-sensitive .kh extension."
  (and (stringp filename) (equal (file-name-extension filename) "kh")))

(defun khan--retain-source-policy ()
  "Restore .kh denials after any major mode clears buffer-local variables.
Emacs runs this hook before `run-mode-hooks' applies file/directory locals."
  (when (khan--source-file-p buffer-file-name)
    (khan--deny-source-locals)))

;; Global registration survives kill-all-local-variables; the callback itself is
;; strictly filename-scoped and leaves other file types' local-variable policy alone.
(add-hook 'change-major-mode-after-body-hook #'khan--retain-source-policy -90)

(defun khan--visit-guard (function filename &rest arguments)
  "Deny source-local setup before `find-file-noselect' chooses a major mode.
All other file extensions retain their original visiting policy."
  (if (khan--source-file-p filename)
      (let ((enable-local-variables nil)
            (enable-dir-local-variables nil)
            (enable-local-eval nil)
            (auto-save-default nil))
        (apply function filename arguments))
    (apply function filename arguments)))

(defun khan--auto-mode-guard (function &optional keep-mode-if-same)
  "A .kh extension wins over source cookies, shebangs, and content-based modes."
  (if (khan--source-file-p buffer-file-name)
      (let ((enable-local-variables nil)
            (enable-dir-local-variables nil)
            (enable-local-eval nil))
        (unless (and keep-mode-if-same (eq major-mode 'khan-mode))
          (khan-mode)))
    (funcall function keep-mode-if-same)))

(advice-add 'find-file-noselect :around #'khan--visit-guard)
(advice-add 'set-auto-mode :around #'khan--auto-mode-guard)

(defun khan--uri-valid-p (uri)
  "Match the server's narrow local URI profile, without widening it."
  (and (stringp uri)
       (string-match-p "\\`file:///[!-~]+\\'" uri)
       (let ((path (substring uri 7)))
         (not (or (string-match-p "[%\\\\?#]" path)
                  (string-match-p "//" path)
                  (string-match-p "/\\.\\.?\\(?:/\\|\\'\\)" path)
                  (string-suffix-p "/" path))))))

(defun khan--require-eglot ()
  "Load the selected client; never install or substitute another client."
  (unless (string= emacs-version "30.2")
    (user-error "Khan Eglot adapter requires the reviewed GNU Emacs 30.2 profile"))
  (unless (require 'eglot nil t)
    (user-error "Eglot unavailable; major mode still works (no fallback client)"))
  ;; These helpers are deliberately pinned, not a stable cross-version API.
  (unless (and (fboundp 'eglot--signal-textDocument/didChange)
               (fboundp 'eglot--track-changes-fetch)
               (fboundp 'eglot--workspace-configuration-plist)
               (fboundp 'eglot--shutdown-requested)
               (fboundp 'jsonrpc--process)
               (boundp 'track-changes--trackers)
               (boundp 'eglot--change-idle-timer)
               (boundp 'eglot--versioned-identifier))
    (user-error "Eglot/jsonrpc compatibility helpers unavailable")))

(defun khan--eglot-contact (&optional _interactive _project)
  "Registration contact accepts only a grant established by `khan-lsp-start'."
  (unless khan--grant
    (user-error "No Khan grant; use M-x khan-lsp-start explicitly"))
  (cons 'khan-eglot-server
        (append (copy-sequence (plist-get khan--grant :command))
                (list :initializationOptions
                      (list :khan (list :languageProfile (plist-get khan--grant :profile)))))))

(with-eval-after-load 'eglot
  (defclass khan-eglot-server (eglot-lsp-server)
    ((grant-buffer :initform (current-buffer) :reader khan--grant-buffer)
     (grant :initform (copy-tree khan--grant) :reader khan--server-grant)))
  (defun khan--workspace-configuration-guard (function server &optional path)
    "Khan has no directory-local workspace configuration, including at startup.
Other Eglot server classes retain their original configuration policy."
    (if (object-of-class-p server 'khan-eglot-server)
        nil
      (funcall function server path)))
  ;; A let-binding of a buffer-local denial need not protect a fresh temporary
  ;; buffer. Gate the actual pinned helper as well as server-initiated requests.
  (advice-add 'eglot--workspace-configuration-plist :around #'khan--workspace-configuration-guard)
  (cl-defmethod eglot-handle-request
    ((_server khan-eglot-server) (_method (eql workspace/configuration)) &key items)
    "Return empty configuration objects without visiting scope URIs or dir locals."
    (vconcat (mapcar (lambda (_item) (make-hash-table :test #'equal :size 0)) items)))
  ;; Eglot 1.17.30 otherwise ignores publishDiagnostics.version.  Keep its
  ;; single Flymake producer, but reject other URI/session/version snapshots.
  (cl-defmethod eglot-handle-notification :around
    ((server khan-eglot-server) (_method (eql textDocument/publishDiagnostics)) &rest parameters)
    (let ((buffer (khan--grant-buffer server)))
      (when (buffer-live-p buffer)
        (with-current-buffer buffer
          (when (and (equal khan--grant (khan--server-grant server))
                     (not (eglot--shutdown-requested server))
                     (eglot-managed-p)
                     (eq server (eglot-current-server))
                     (equal (plist-get parameters :uri) (plist-get khan--grant :uri)))
            (eglot--track-changes-fetch eglot--track-changes)
            (when (equal (plist-get parameters :version) eglot--versioned-identifier)
              (cl-call-next-method)))))))
  (add-to-list 'eglot-server-programs '((khan-mode :language-id "khan") . khan--eglot-contact)))

(defun khan-lsp-start ()
  "Start Eglot for this buffer using reviewed global executable/root/profile.
No workspace discovery, project-local settings, automatic starts, or module grants."
  (interactive)
  (unless (derived-mode-p 'khan-mode) (user-error "Not a Khan buffer"))
  (when khan--grant (user-error "Session active; stop before changing profile/root/executable"))
  (dolist (variable '(khan-lsp-command khan-lsp-root-uri khan-lsp-profile))
    (when (local-variable-p variable)
      (user-error "Rejecting file/buffer-local execution configuration: %s" variable)))
  (let ((command (copy-tree khan-lsp-command))
        (root khan-lsp-root-uri)
        (profile khan-lsp-profile))
    (unless (and (consp command) (cl-every #'stringp command)
                 (file-name-absolute-p (car command))
                 (not (file-remote-p (car command))) (file-executable-p (car command)))
      (user-error "Set khan-lsp-command to a trusted absolute executable plus argv"))
    (unless (and (member profile khan--profiles) (khan--uri-valid-p root))
      (user-error "Set an explicit supported khan-lsp-profile and normalized khan-lsp-root-uri"))
    (unless (and buffer-file-name (not (file-remote-p buffer-file-name)))
      (user-error "Only named local file buffers have supported URI identities"))
    (khan--require-eglot)
    (when (or (eglot-current-server) (bound-and-true-p lsp-mode)
              (bound-and-true-p flycheck-mode))
      (user-error "Another LSP/lint owner exists; disable it before starting Khan"))
    (let ((uri (eglot-path-to-uri buffer-file-name))
          (root-path (substring root 7)))
      (unless (and (khan--uri-valid-p uri) (string-prefix-p (concat root "/") uri))
        (user-error "Unsupported escaped/non-ASCII buffer URI, or outside explicit root"))
      (unless (equal root (eglot-path-to-uri root-path))
        (user-error "Root must match Eglot's canonical URI; symlink/alias grant rejected"))
      (setq khan--generation (1+ khan--generation)
            khan--grant (list :uri uri :root root :profile (copy-sequence profile)
                              :command command :generation khan--generation)
            khan--project (list 'khan-grant (file-name-as-directory root-path) uri khan--generation))
      (setq-local eglot-workspace-configuration nil)
      (setq-local eglot-autoreconnect nil)
      (setq-local eglot-extend-to-xref nil)
      (setq-local eglot-events-buffer-config '(:size 0 :format full))
      (condition-case error-data
          (let ((eglot-sync-connect t)
                ;; Eglot's startup configuration helper uses a temporary
                ;; buffer, so source-buffer local denials alone are insufficient.
                (enable-local-variables nil)
                (enable-dir-local-variables nil)
                (enable-local-eval nil)
                (eglot-workspace-configuration nil)
                (eglot-autoreconnect nil)
                (eglot-connect-timeout 10)
                (eglot-events-buffer-config '(:size 0 :format full)))
            (setq khan--server
                  (eglot '(khan-mode) khan--project 'khan-eglot-server
                         (cdr (khan--eglot-contact)) '("khan")))
            (unless (and khan--server (eglot-managed-p))
              (error "Eglot did not manage the granted buffer"))
            ;; Eglot's Flymake backend is the single compiler diagnostic owner.
            (setq-local flymake-diagnostic-functions '(eglot-flymake-backend))
            (setq khan-last-error nil)
            khan--server)
        (error (khan-lsp-stop) (signal (car error-data) (cdr error-data)))))))

(defun khan--shutdown (server)
  "Close SERVER through its existing Eglot/jsonrpc connection.
Unlike `eglot-shutdown', never implicitly flush an ambient current buffer."
  (let ((owner (khan--grant-buffer server))
        (events (jsonrpc-events-buffer server)))
    (setf (eglot--shutdown-requested server) t)
    (unwind-protect
        (progn
          (when (buffer-live-p owner)
            (with-current-buffer owner
              (when (eq khan--server server)
                (when eglot--change-idle-timer
                  (cancel-timer eglot--change-idle-timer)
                  (setq eglot--change-idle-timer nil))
                ;; Killing/changing mode may already have detached the tracker.
                ;; Shutdown itself does not require a final analysis snapshot.
                ;; Only flush if this exact owner still has a registered tracker.
                (when (and (eglot-managed-p)
                           (eq (eglot-current-server) server)
                           eglot--track-changes
                           (memq eglot--track-changes track-changes--trackers))
                  (eglot--signal-textDocument/didChange)))))
          (jsonrpc-request server :shutdown nil :timeout 1.5)
          (jsonrpc-notify server :exit nil))
      ;; Same cleanup/sentinel path as Emacs 30.2 eglot-shutdown, without its
      ;; current-buffer-dependent eglot--request wrapper. Errors still propagate.
      (unwind-protect
          (jsonrpc-shutdown server t)
        (when (buffer-live-p events) (kill-buffer events))))))

(defun khan-lsp-stop ()
  "Revoke this grant, suppress pending edits, and terminate this Eglot session."
  (interactive)
  (setq khan--pending nil)
  (let ((server khan--server))
    (unwind-protect
        (when server
          (if (jsonrpc-running-p server)
              (khan--shutdown server)
            (let ((owner (khan--grant-buffer server)))
              (when (buffer-live-p owner)
                (with-current-buffer owner
                  (when (and (eq khan--server server) eglot--change-idle-timer)
                    (cancel-timer eglot--change-idle-timer)
                    (setq eglot--change-idle-timer nil)))))))
      (setq khan--server nil khan--grant nil khan--project nil))))

(defun khan--buffer-text ()
  (save-restriction (widen) (buffer-substring-no-properties (point-min) (point-max))))

(defun khan--format-current-p (snapshot)
  "Reject changed, closed, switched, reconnected, or revoked request identities."
  (let ((buffer (plist-get snapshot :buffer))
        (server (plist-get snapshot :server))
        (window (plist-get snapshot :window)))
    (and (buffer-live-p buffer) (window-live-p window)
         (eq (selected-window) window) (eq (window-buffer window) buffer)
         (with-current-buffer buffer
           (and (eq khan--pending snapshot)
                (equal khan--grant (plist-get snapshot :grant))
                (eq server khan--server) (eq server (eglot-current-server))
                (jsonrpc-running-p server)
                (eq (jsonrpc--process server) (plist-get snapshot :process))
                (= eglot--versioned-identifier (plist-get snapshot :version))
                (= (buffer-chars-modified-tick) (plist-get snapshot :tick))
                (equal (eglot-path-to-uri buffer-file-name) (plist-get snapshot :uri))
                (equal (khan--buffer-text) (plist-get snapshot :text)))))))

(defun khan--format-error (snapshot message-text)
  (when (buffer-live-p (plist-get snapshot :buffer))
    (with-current-buffer (plist-get snapshot :buffer)
      (when (eq khan--pending snapshot)
        (setq khan--pending nil khan-format-status 'rejected khan-last-error message-text)
        (message "Khan: %s" message-text)))))

(defun khan--utf16-length (text)
  (cl-loop for char across text sum (if (> char #xffff) 2 1)))

(defun khan--format-result (snapshot edits)
  (if (not (khan--format-current-p snapshot))
      (khan--format-error snapshot "Discarded stale formatting response (buffer/version/session changed)")
    (condition-case error-data
        (with-current-buffer (plist-get snapshot :buffer)
          (unless (and (vectorp edits) (<= (length edits) 1))
            (error "Expected [] or one whole-document TextEdit"))
          (if (zerop (length edits))
              (setq khan--pending nil khan-format-status 'unchanged khan-last-error nil)
            (let* ((edit (aref edits 0))
                   (range (plist-get edit :range))
                   (text (plist-get edit :newText))
                   (lines (split-string (plist-get snapshot :text) "\r\n\\|\r\\|\n" nil))
                   (start (plist-get range :start))
                   (end (plist-get range :end)))
              (unless (and (equal (plist-get start :line) 0)
                           (equal (plist-get start :character) 0)
                           (equal (plist-get end :line) (1- (length lines)))
                           (equal (plist-get end :character) (khan--utf16-length (car (last lines))))
                           (stringp text) (<= (string-bytes text) (* 1024 1024))
                            (not (string-match-p "[\r\0]" text)))
                (error "Invalid whole-document UTF-16 range or replacement text"))
              (if (equal text (plist-get snapshot :text))
                  (setq khan-format-status 'unchanged)
                (when buffer-read-only (error "Buffer is read-only"))
                (let ((replacement (generate-new-buffer " *khan-format*")))
                  (unwind-protect
                      (progn
                        (with-current-buffer replacement (insert text))
                        (undo-boundary)
                        (save-excursion
                          (save-restriction
                            (widen)
                            (atomic-change-group (replace-buffer-contents replacement))))
                        (undo-boundary)
                        (setq khan-format-status 'applied))
                    (kill-buffer replacement))))
              (setq khan--pending nil khan-last-error nil))))
      (error (khan--format-error snapshot (error-message-string error-data))))))

(defun khan-format-buffer ()
  "Request standard memory-only formatting for the unsaved full buffer.
Four spaces; no save, shell pipeline, private disk file, or automatic format-on-save."
  (interactive)
  (khan--require-eglot)
  (unless (and khan--grant khan--server (eglot-managed-p)
               (eq khan--server (eglot-current-server)) (jsonrpc-running-p khan--server))
    (user-error "No live explicit Khan session; use M-x khan-lsp-start"))
  (unless (eglot-server-capable :documentFormattingProvider)
    (user-error "Server does not advertise textDocument/formatting"))
  ;; The pinned helper fetches track-changes and sends full synchronization
  ;; before jsonrpc submits the formatting request on the same connection.
  (eglot--signal-textDocument/didChange)
  (let* ((text (khan--buffer-text))
         (snapshot (list :buffer (current-buffer) :window (selected-window)
                         :server khan--server :process (jsonrpc--process khan--server)
                         :grant (copy-tree khan--grant) :uri (plist-get khan--grant :uri)
                         :version eglot--versioned-identifier
                         :tick (buffer-chars-modified-tick) :text text)))
    (when (> (string-bytes text) (* 1024 1024)) (user-error "Source exceeds 1 MiB"))
    (setq khan--pending snapshot khan-format-status 'pending)
    (jsonrpc-async-request
     khan--server :textDocument/formatting
     (list :textDocument (list :uri (plist-get snapshot :uri))
           :options '(:tabSize 4 :insertSpaces t))
     :success-fn (lambda (edits) (khan--format-result snapshot edits))
     :error-fn (lambda (error-data) (khan--format-error snapshot (format "%S" error-data)))
     :timeout 10
     :timeout-fn (lambda () (khan--format-error snapshot "Formatting request timed out")))))

(autoload 'khan-check "khan-check" "Explicit saved-file compiler diagnostics through Flymake." t)

(provide 'khan-mode)
;;; khan-mode.el ends here
