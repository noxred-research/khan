;;; khan-check.el --- Explicit saved-file Khan diagnostics through Flymake -*- lexical-binding: t; -*-

;; The documented CLI fallback, not a second analysis owner.  `khan-check' runs
;; `khan check FILE --diagnostics' for the saved file of this buffer and shows the
;; compiler's own diagnostics through Flymake.  It never runs on its own: no
;; on-save, idle or mode-enable start.  It refuses unsaved buffers, buffers whose
;; Eglot/LSP grant is the diagnostic owner, buffer-local configuration, relative
;; or non-executable programs.  The process is started from an argument vector
;; (no shell) with a bounded output and wall time.  Compiler failure, malformed
;; reports and unexpected exit codes are reported as a Flymake panic, never as an
;; empty (clean) result.

;;; Code:

(require 'cl-lib)
(require 'subr-x)
(require 'flymake)
(require 'khan-mode)

(defcustom khan-check-command nil
  "Trusted absolute executable and argv prefix for `khan-check'.
Set it from reviewed user configuration, for example (\"/abs/khan\")."
  :type '(repeat string) :group 'khan :risky t)
(defcustom khan-check-profile nil
  "Explicit language profile name for `khan-check'."
  :type '(choice (const nil) string) :group 'khan :risky t)

(defconst khan-check--max-bytes 1048576)
(defconst khan-check--timeout 20 "Ceiling in seconds; `khan-check-timeout' can only lower it.")
(defcustom khan-check-timeout nil
  "Optional wall-time budget in seconds for `khan-check', never above 20."
  :type '(choice (const nil) number) :group 'khan :risky t)
(defvar-local khan-check-status nil
  "One of nil, `running', `clean', `diagnostics' or `refused'.")
(defvar-local khan-check-count nil)
(defvar-local khan-check-snapshot nil)
(defvar-local khan-check--process nil)

(defun khan-check--refusal ()
  "Return a string explaining why a check cannot start, or nil."
  (cond
   ((not (derived-mode-p 'khan-mode)) "Not a Khan buffer")
   ((or (local-variable-p 'khan-check-command) (local-variable-p 'khan-check-profile))
    "Rejecting file/buffer-local execution configuration")
   ((not (and (consp khan-check-command) (cl-every #'stringp khan-check-command)
              (file-name-absolute-p (car khan-check-command))
              (not (file-remote-p (car khan-check-command)))
              (file-executable-p (car khan-check-command))))
    "Set khan-check-command to a trusted absolute executable plus argv")
   ((not (member khan-check-profile khan--profiles))
    "Set an explicit supported khan-check-profile")
   ((or khan--grant khan--server (bound-and-true-p lsp-mode) (bound-and-true-p flycheck-mode))
    "Another LSP/lint owner exists for this buffer; stop it before khan-check")
   ((not (and buffer-file-name (not (file-remote-p buffer-file-name))
              (file-regular-p buffer-file-name)
              (string-match-p "\\`/[!-~]*\\'" buffer-file-name)))
    "Only a saved local file with a plain absolute path can be checked")
   ((buffer-modified-p)
    "Buffer has unsaved changes; khan check reads the saved file only (save, or use the LSP session for unsaved text)")))

(defun khan-check--position (bytes offset)
  "Buffer position of byte OFFSET in the unibyte string BYTES, as line/column.
Counts LF line starts and decodes the column as UTF-8, so CRLF files and
non-ASCII text map to the visited buffer's characters."
  (let* ((offset (min offset (length bytes)))
         (line 1) (start 0) (index 0))
    (while (< index offset)
      (when (eq (aref bytes index) ?\n)
        (setq line (1+ line) start (1+ index)))
      (setq index (1+ index)))
    (let ((text (decode-coding-string (substring bytes start offset) 'utf-8 t)))
      (cons line (length (string-trim-right text "\r"))))))

(defun khan-check--source-position (buffer line column)
  (with-current-buffer buffer
    (save-excursion
      (goto-char (point-min))
      (forward-line (1- line))
      (min (line-end-position) (+ (point) column)))))

(defun khan-check--finish (buffer process report-fn stdout)
  "Turn the exit state and STDOUT of PROCESS into a Flymake report."
  (let* ((code (process-exit-status process))
         (report (condition-case nil
                     (with-temp-buffer
                       (insert stdout)
                       (goto-char (point-min))
                       (json-parse-buffer :object-type 'alist :array-type 'list))
                   (error nil)))
         (diagnostics (and (listp report) (alist-get 'diagnostics report))))
    (cond
     ((not (buffer-live-p buffer)) nil)
     ((not (and (listp report)
                (equal (alist-get 'kind report) "khan-diagnostic-report")
                (equal (alist-get 'span_encoding report) "utf-8-bytes")
                (listp diagnostics)
                (memq code '(0 1))
                (eq (= code 0) (null diagnostics))))
      (with-current-buffer buffer
        (setq khan-check-status 'refused
              khan-last-error (format "khan check failed (exit %S): no usable diagnostic report" code)))
      (funcall report-fn :panic :explanation
               (format "khan check failed (exit %S): no usable diagnostic report" code)))
     (t
      (let* ((file (buffer-local-value 'buffer-file-name buffer))
             (bytes (with-temp-buffer
                      (set-buffer-multibyte nil)
                      (insert-file-contents-literally file)
                      (buffer-string)))
             (found
              (mapcar
               (lambda (diagnostic)
                 (let* ((span (alist-get 'span diagnostic))
                        (from (khan-check--position bytes (alist-get 'start span)))
                        (to (khan-check--position bytes (alist-get 'end span)))
                        (beg (khan-check--source-position buffer (car from) (cdr from)))
                        (end (khan-check--source-position buffer (car to) (cdr to))))
                   (flymake-make-diagnostic
                    buffer beg (max end (min (1+ beg) (with-current-buffer buffer (point-max))))
                    :error
                    (format "%s: %s" (alist-get 'code diagnostic)
                            (car (split-string (alist-get 'message diagnostic) "\n"))))))
               diagnostics)))
        (with-current-buffer buffer
          (setq khan-check-status (if found 'diagnostics 'clean)
                khan-check-count (length found)
                khan-check-snapshot file
                khan-last-error nil))
        (funcall report-fn found))))))

(defun khan-check--panic (buffer report-fn message)
  (when (buffer-live-p buffer)
    (with-current-buffer buffer
      (setq khan-check-status 'refused khan-last-error message)))
  (funcall report-fn :panic :explanation message))

(defun khan-check-flymake (report-fn &rest _arguments)
  "Flymake backend running the saved-file CLI check once per explicit request.
Exactly one report is delivered per started process."
  (let ((refusal (khan-check--refusal))
        (buffer (current-buffer)))
    (when (process-live-p khan-check--process)
      (kill-process khan-check--process))
    (if refusal
        (khan-check--panic buffer report-fn refusal)
      (let* ((stdout (generate-new-buffer " *khan-check*" t))
             (stderr (generate-new-buffer " *khan-check-stderr*" t))
             (done nil)
             (overflow nil)
             (command (append khan-check-command
                              (list "check" buffer-file-name "--diagnostics"
                                    "--language-profile" khan-check-profile)))
             (process nil))
        (setq process
              (make-process
               :name "khan-check" :buffer stdout :stderr stderr :command command
               :connection-type 'pipe :noquery t
               :filter (lambda (process text)
                         (with-current-buffer (process-buffer process)
                           (if (> (+ (buffer-size) (string-bytes text)) khan-check--max-bytes)
                               (progn (setq overflow t) (kill-process process))
                             (goto-char (point-max))
                             (insert text))))
               :sentinel
               (lambda (process _event)
                 (unless (or (process-live-p process) done)
                   (setq done t)
                   (unwind-protect
                       (when (eq process (buffer-local-value 'khan-check--process buffer))
                         (if overflow
                             (khan-check--panic buffer report-fn
                                                "khan check exceeded its output budget")
                           (khan-check--finish buffer process report-fn
                                               (with-current-buffer stdout (buffer-string)))))
                     (kill-buffer stdout)
                     (when (buffer-live-p stderr) (kill-buffer stderr)))))))
        (setq khan-check--process process khan-check-status 'running)
        (run-with-timer (if (and (numberp khan-check-timeout) (> khan-check-timeout 0))
                            (min khan-check-timeout khan-check--timeout)
                          khan-check--timeout)
                        nil
                        (lambda ()
                          (when (and (not done) (process-live-p process))
                            (setq done t)
                            (when (buffer-live-p buffer)
                              (with-current-buffer buffer (setq khan-check--process nil)))
                            (kill-process process)
                            (khan-check--panic buffer report-fn
                                               "khan check exceeded its time budget"))))))))


;;;###autoload
(defun khan-check ()
  "Check the saved file with the compiler and show its diagnostics in Flymake."
  (interactive)
  (let ((refusal (khan-check--refusal)))
    (when refusal
      (setq khan-check-status 'refused khan-last-error refusal)
      (user-error "%s" refusal)))
  (setq-local flymake-diagnostic-functions '(khan-check-flymake)
              flymake-start-on-flymake-mode nil
              flymake-start-on-save-buffer nil
              flymake-no-changes-timeout nil)
  ;; A previous panic disables its backend until the mode is toggled.
  (when flymake-mode (flymake-mode -1))
  (flymake-mode 1)
  (flymake-start nil t))

(provide 'khan-check)
;;; khan-check.el ends here
