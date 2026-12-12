using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Drawing;
using System.IO;
using System.IO.Compression;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text;
using System.Threading.Tasks;
using System.Windows.Forms;
using Microsoft.Win32;

namespace AntigravityRustSetup
{
    internal static class Program
    {
        internal const string AppName = "Antigravity Rust";
        internal const string AppVersion = "2.40.0";
        internal const string UninstallKeyName = @"Software\Microsoft\Windows\CurrentVersion\Uninstall\AntigravityRust";
        internal const string WebView2DownloadUrl = "https://go.microsoft.com/fwlink/p/?LinkId=2124703";
        internal static readonly byte[] FooterMagic = Encoding.ASCII.GetBytes("AGYRUSTSFX01"); // 12 bytes

        internal const long ExpectedRustExeBytes = __EXPECTED_RUST_BYTES__L;
        internal const string ExpectedRustExeSha256 = "__EXPECTED_RUST_SHA256__";
        internal const long ExpectedLsExeBytes = __EXPECTED_LS_BYTES__L;
        internal const string ExpectedLsExeSha256 = "__EXPECTED_LS_SHA256__";
        internal const int ExpectedEntryCount = __EXPECTED_ENTRY_COUNT__;
        internal static bool IsLiteBuild { get { return ExpectedLsExeBytes <= 0L; } }

        [DllImport("kernel32.dll")]
        private static extern bool AttachConsole(int dwProcessId);

        [STAThread]
        private static int Main(string[] args)
        {
            if (args.Length > 0)
            {
                AttachConsole(-1);
                if (HasFlag(args, "--self-test"))
                {
                    return RunSelfTest();
                }
                if (HasFlag(args, "--install"))
                {
                    string dir = GetArgValue(args, "--install") ?? InstallerCore.DefaultInstallDir();
                    bool shortcuts = !HasFlag(args, "--no-shortcuts");
                    bool registry = !HasFlag(args, "--no-registry");
                    bool launch = !HasFlag(args, "--no-launch");
                    try
                    {
                        InstallerCore.Install(dir, shortcuts, shortcuts, registry, launch, Console.WriteLine, null);
                        Console.WriteLine("INSTALL_CLI=OK");
                        return 0;
                    }
                    catch (Exception ex)
                    {
                        Console.Error.WriteLine("INSTALL_CLI=FAIL " + ex.Message);
                        return 1;
                    }
                }
                if (HasFlag(args, "--uninstall"))
                {
                    string dir = GetArgValue(args, "--uninstall") ?? InstallerCore.DefaultInstallDir();
                    bool registry = !HasFlag(args, "--no-registry");
                    bool silent = HasFlag(args, "--silent");
                    if (!silent)
                    {
                        Application.EnableVisualStyles();
                        Application.SetCompatibleTextRenderingDefault(false);
                        var ask = MessageBox.Show(
                            "Удалить " + AppName + " из папки:\n" + dir + "\n\n(Ваши чаты и настройки в AppData останутся нетронутыми.)",
                            AppName + " — Удаление",
                            MessageBoxButtons.YesNo,
                            MessageBoxIcon.Question);
                        if (ask != DialogResult.Yes) return 0;
                    }
                    try
                    {
                        InstallerCore.Uninstall(dir, registry, Console.WriteLine);
                        if (!silent)
                        {
                            MessageBox.Show(AppName + " успешно удалён.", AppName, MessageBoxButtons.OK, MessageBoxIcon.Information);
                        }
                        Console.WriteLine("UNINSTALL_CLI=OK");
                        return 0;
                    }
                    catch (Exception ex)
                    {
                        if (!silent)
                        {
                            MessageBox.Show("Ошибка удаления:\n" + ex.Message, AppName, MessageBoxButtons.OK, MessageBoxIcon.Error);
                        }
                        Console.Error.WriteLine("UNINSTALL_CLI=FAIL " + ex.Message);
                        return 1;
                    }
                }
            }

            Application.EnableVisualStyles();
            Application.SetCompatibleTextRenderingDefault(false);
            Application.Run(new SetupForm());
            return 0;
        }

        private static bool HasFlag(string[] args, string flag)
        {
            foreach (var a in args)
                if (string.Equals(a, flag, StringComparison.OrdinalIgnoreCase)) return true;
            return false;
        }

        private static string GetArgValue(string[] args, string flag)
        {
            for (int i = 0; i < args.Length - 1; i++)
            {
                if (string.Equals(args[i], flag, StringComparison.OrdinalIgnoreCase) && !args[i + 1].StartsWith("--"))
                    return args[i + 1];
            }
            return null;
        }

        private static int RunSelfTest()
        {
            try
            {
                string selfPath = Assembly.GetExecutingAssembly().Location;
                long offset, length;
                if (!InstallerCore.TryReadSfxFooter(selfPath, out offset, out length))
                {
                    Console.Error.WriteLine("SELF_TEST=FAIL missing SFX footer");
                    return 2;
                }
                Console.WriteLine("SFX_OFFSET=" + offset);
                Console.WriteLine("SFX_LENGTH=" + length);

                using (var fs = new FileStream(selfPath, FileMode.Open, FileAccess.Read, FileShare.Read))
                using (var sub = new SubStream(fs, offset, length))
                using (var zip = new ZipArchive(sub, ZipArchiveMode.Read, true))
                {
                    Console.WriteLine("ENTRIES=" + zip.Entries.Count);
                    if (zip.Entries.Count != ExpectedEntryCount)
                    {
                        Console.Error.WriteLine("SELF_TEST=FAIL entry count mismatch");
                        return 3;
                    }
                    VerifyEntry(zip, "antigravity-rust.exe", ExpectedRustExeBytes, ExpectedRustExeSha256);
                    if (!IsLiteBuild)
                    {
                        VerifyEntry(zip, "resources/bin/language_server.exe", ExpectedLsExeBytes, ExpectedLsExeSha256);
                    }
                }
                string wv2 = InstallerCore.DetectWebView2Version();
                Console.WriteLine("WEBVIEW2=" + (string.IsNullOrEmpty(wv2) ? "MISSING" : wv2));
                Console.WriteLine("SELF_TEST=OK");
                return 0;
            }
            catch (Exception ex)
            {
                Console.Error.WriteLine("SELF_TEST=FAIL " + ex.Message);
                return 1;
            }
        }

        private static void VerifyEntry(ZipArchive zip, string name, long expectedBytes, string expectedSha)
        {
            var entry = zip.GetEntry(name);
            if (entry == null) throw new Exception("Missing zip entry: " + name);
            if (entry.Length != expectedBytes)
                throw new Exception(name + " size mismatch: got " + entry.Length + " expected " + expectedBytes);

            string sha;
            using (var s = entry.Open())
            using (var sha256 = SHA256.Create())
            {
                sha = BitConverter.ToString(sha256.ComputeHash(s)).Replace("-", "").ToLowerInvariant();
            }
            Console.WriteLine("VERIFIED " + name + " bytes=" + entry.Length + " sha256=" + sha);
            if (!string.Equals(sha, expectedSha, StringComparison.OrdinalIgnoreCase))
                throw new Exception(name + " SHA256 mismatch: got " + sha + " expected " + expectedSha);
        }
    }

    internal sealed class SubStream : Stream
    {
        private readonly Stream _base;
        private readonly long _offset;
        private readonly long _length;
        private long _pos;

        public SubStream(Stream baseStream, long offset, long length)
        {
            _base = baseStream;
            _offset = offset;
            _length = length;
            _pos = 0;
            _base.Seek(_offset, SeekOrigin.Begin);
        }

        public override bool CanRead { get { return true; } }
        public override bool CanSeek { get { return true; } }
        public override bool CanWrite { get { return false; } }
        public override long Length { get { return _length; } }
        public override long Position
        {
            get { return _pos; }
            set { Seek(value, SeekOrigin.Begin); }
        }

        public override int Read(byte[] buffer, int offset, int count)
        {
            long remaining = _length - _pos;
            if (remaining <= 0) return 0;
            int toRead = (int)Math.Min(count, remaining);
            _base.Seek(_offset + _pos, SeekOrigin.Begin);
            int read = _base.Read(buffer, offset, toRead);
            _pos += read;
            return read;
        }

        public override long Seek(long offset, SeekOrigin origin)
        {
            long target;
            switch (origin)
            {
                case SeekOrigin.Begin: target = offset; break;
                case SeekOrigin.Current: target = _pos + offset; break;
                case SeekOrigin.End: target = _length + offset; break;
                default: throw new ArgumentOutOfRangeException("origin");
            }
            if (target < 0) target = 0;
            if (target > _length) target = _length;
            _pos = target;
            _base.Seek(_offset + _pos, SeekOrigin.Begin);
            return _pos;
        }

        public override void Flush() { }
        public override void SetLength(long value) { throw new NotSupportedException(); }
        public override void Write(byte[] buffer, int offset, int count) { throw new NotSupportedException(); }
    }

    internal static class InstallerCore
    {
        public static string DefaultInstallDir()
        {
            return Path.Combine(
                Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
                "Programs",
                "AntigravityRust");
        }

        public static string DesktopShortcutPath()
        {
            return Path.Combine(
                Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory),
                "Antigravity Rust.lnk");
        }

        public static string StartMenuShortcutPath()
        {
            return Path.Combine(
                Environment.GetFolderPath(Environment.SpecialFolder.Programs),
                "Antigravity Rust.lnk");
        }

        public static string DetectOfficialLanguageServer()
        {
            string envPath = Environment.GetEnvironmentVariable("ANTIGRAVITY_LS_BIN");
            if (!string.IsNullOrWhiteSpace(envPath) && File.Exists(envPath.Trim()))
                return envPath.Trim();

            string localApp = Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
            string pf = Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles);
            string[] candidates = new[]
            {
                Path.Combine(localApp, "Programs", "Antigravity", "resources", "bin", "language_server.exe"),
                Path.Combine(localApp, "Programs", "antigravity", "resources", "bin", "language_server.exe"),
                Path.Combine(pf, "Antigravity", "resources", "bin", "language_server.exe")
            };
            foreach (var c in candidates)
                if (File.Exists(c)) return c;
            return null;
        }

        private static void DeleteFileWithRetry(string path)
        {
            for (int i = 0; i < 15; i++)
            {
                try
                {
                    if (!File.Exists(path)) return;
                    File.Delete(path);
                    return;
                }
                catch (IOException) { if (i == 14) throw; System.Threading.Thread.Sleep(200); }
                catch (UnauthorizedAccessException) { if (i == 14) throw; System.Threading.Thread.Sleep(200); }
            }
        }

        public static string DetectWebView2Version()
        {
            string[] paths = new[]
            {
                @"SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}",
                @"SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}",
            };
            foreach (var root in new[] { Registry.LocalMachine, Registry.CurrentUser })
            {
                foreach (var p in paths)
                {
                    try
                    {
                        using (var k = root.OpenSubKey(p))
                        {
                            if (k != null)
                            {
                                var pv = k.GetValue("pv") as string;
                                if (!string.IsNullOrWhiteSpace(pv) && pv != "0.0.0.0")
                                    return pv;
                            }
                        }
                    }
                    catch { }
                }
            }
            return null;
        }

        public static bool TryReadSfxFooter(string exePath, out long offset, out long length)
        {
            offset = 0;
            length = 0;
            const int footerSize = 8 + 8 + 12;
            using (var fs = new FileStream(exePath, FileMode.Open, FileAccess.Read, FileShare.Read))
            {
                if (fs.Length < footerSize) return false;
                fs.Seek(-footerSize, SeekOrigin.End);
                byte[] buf = new byte[footerSize];
                if (fs.Read(buf, 0, footerSize) != footerSize) return false;
                for (int i = 0; i < Program.FooterMagic.Length; i++)
                {
                    if (buf[16 + i] != Program.FooterMagic[i]) return false;
                }
                offset = BitConverter.ToInt64(buf, 0);
                length = BitConverter.ToInt64(buf, 8);
                return offset > 0 && length > 0 && (offset + length + footerSize == fs.Length);
            }
        }

        private static void StopProcessesInDir(string dir, Action<string> log)
        {
            string normDir = Path.GetFullPath(dir).TrimEnd('\\') + "\\";
            foreach (var name in new[] { "antigravity-rust", "language_server" })
            {
                try
                {
                    foreach (var p in Process.GetProcessesByName(name))
                    {
                        try
                        {
                            string pPath = p.MainModule != null ? p.MainModule.FileName : null;
                            if (!string.IsNullOrEmpty(pPath) &&
                                pPath.StartsWith(normDir, StringComparison.OrdinalIgnoreCase))
                            {
                                log("Останавливаю процесс: " + Path.GetFileName(pPath) + " (PID " + p.Id + ")");
                                try { p.CloseMainWindow(); } catch { }
                                if (!p.WaitForExit(2000))
                                {
                                    p.Kill();
                                    p.WaitForExit(3000);
                                }
                            }
                        }
                        catch { }
                    }
                }
                catch { }
            }
        }

        private static string ComputeSha256(string filePath)
        {
            using (var fs = new FileStream(filePath, FileMode.Open, FileAccess.Read, FileShare.Read))
            using (var sha = SHA256.Create())
            {
                return BitConverter.ToString(sha.ComputeHash(fs)).Replace("-", "").ToLowerInvariant();
            }
        }

        public static void Install(
            string installDir,
            bool createDesktopShortcut,
            bool createStartMenuShortcut,
            bool writeRegistry,
            bool launchAfter,
            Action<string> log,
            Action<int> progress)
        {
            string selfPath = Assembly.GetExecutingAssembly().Location;
            long payloadOffset, payloadLength;
            if (!TryReadSfxFooter(selfPath, out payloadOffset, out payloadLength))
                throw new Exception("Встроенный архив не найден (возможно, это Uninstall.exe).");

            Action<int> report = (pct) => { if (progress != null) progress(pct); };
            report(5);
            log("Целевая папка: " + installDir);

            StopProcessesInDir(installDir, log);
            Directory.CreateDirectory(installDir);
            Directory.CreateDirectory(Path.Combine(installDir, "resources", "bin"));

            report(10);
            using (var fs = new FileStream(selfPath, FileMode.Open, FileAccess.Read, FileShare.Read))
            using (var sub = new SubStream(fs, payloadOffset, payloadLength))
            using (var zip = new ZipArchive(sub, ZipArchiveMode.Read, true))
            {
                long totalUncompressed = 0;
                foreach (var e in zip.Entries) totalUncompressed += e.Length;
                if (totalUncompressed <= 0) totalUncompressed = 1;

                long extractedBytes = 0;
                byte[] copyBuf = new byte[256 * 1024];

                foreach (var entry in zip.Entries)
                {
                    if (string.IsNullOrEmpty(entry.Name)) continue;
                    string relPath = entry.FullName.Replace('/', '\\');
                    string destPath = Path.Combine(installDir, relPath);
                    Directory.CreateDirectory(Path.GetDirectoryName(destPath));
                    log("Распаковка: " + relPath + " (" + (entry.Length / (1024 * 1024)).ToString("0") + " МБ)...");

                    string tmpPath = destPath + ".tmp";
                    using (var inStream = entry.Open())
                    using (var outStream = new FileStream(tmpPath, FileMode.Create, FileAccess.Write, FileShare.None))
                    {
                        int read;
                        while ((read = inStream.Read(copyBuf, 0, copyBuf.Length)) > 0)
                        {
                            outStream.Write(copyBuf, 0, read);
                            extractedBytes += read;
                            int pct = 10 + (int)(extractedBytes * 70L / totalUncompressed);
                            report(Math.Min(80, pct));
                        }
                    }

                    if (File.Exists(destPath)) DeleteFileWithRetry(destPath);
                    File.Move(tmpPath, destPath);
                }
            }

            report(84);
            log("Проверка контрольных сумм SHA-256...");
            string rustExe = Path.Combine(installDir, "antigravity-rust.exe");
            string lsExe = Path.Combine(installDir, "resources", "bin", "language_server.exe");
            string iconPath = Path.Combine(installDir, "icon.ico");

            if (!string.Equals(ComputeSha256(rustExe), Program.ExpectedRustExeSha256, StringComparison.OrdinalIgnoreCase))
                throw new Exception("Ошибка проверки SHA-256 файла antigravity-rust.exe");
            if (!Program.IsLiteBuild)
            {
                if (!string.Equals(ComputeSha256(lsExe), Program.ExpectedLsExeSha256, StringComparison.OrdinalIgnoreCase))
                    throw new Exception("Ошибка проверки SHA-256 файла language_server.exe");
                log("SHA-256 подтверждён для обоих бинарников.");
            }
            else
            {
                log("SHA-256 подтверждён для antigravity-rust.exe.");
                // Remove any stale bundled language_server.exe left over from an older full install
                // so Antigravity Rust always uses the latest official language_server.exe.
                if (File.Exists(lsExe))
                {
                    try
                    {
                        DeleteFileWithRetry(lsExe);
                        log("Удалена устаревшая локальная копия language_server.exe.");
                    }
                    catch { }
                }
                string detectedLs = DetectOfficialLanguageServer();
                if (!string.IsNullOrEmpty(detectedLs))
                    log("Найден официальный language_server.exe: " + detectedLs);
                else
                    log("ВНИМАНИЕ: официальный Google Antigravity не найден! Установи его перед запуском (нужен только language_server.exe).");
            }

            // Write lightweight ~35 KB standalone Uninstall.exe (stub only, without 77 MB payload)
            report(90);
            string uninstallerPath = Path.Combine(installDir, "Uninstall.exe");
            using (var src = new FileStream(selfPath, FileMode.Open, FileAccess.Read, FileShare.Read))
            using (var dst = new FileStream(uninstallerPath, FileMode.Create, FileAccess.Write, FileShare.None))
            {
                byte[] buf = new byte[64 * 1024];
                long remaining = payloadOffset;
                while (remaining > 0)
                {
                    int n = src.Read(buf, 0, (int)Math.Min(buf.Length, remaining));
                    if (n <= 0) break;
                    dst.Write(buf, 0, n);
                    remaining -= n;
                }
            }

            if (createDesktopShortcut)
            {
                CreateShortcut(DesktopShortcutPath(), rustExe, installDir, iconPath, "Antigravity Rust v" + Program.AppVersion);
                log("Создан ярлык на Рабочем столе.");
            }
            if (createStartMenuShortcut)
            {
                CreateShortcut(StartMenuShortcutPath(), rustExe, installDir, iconPath, "Antigravity Rust v" + Program.AppVersion);
                log("Создан ярлык в меню «Пуск».");
            }

            if (writeRegistry)
            {
                using (var key = Registry.CurrentUser.CreateSubKey(Program.UninstallKeyName))
                {
                    if (key != null)
                    {
                        key.SetValue("DisplayName", Program.AppName);
                        key.SetValue("DisplayVersion", Program.AppVersion);
                        key.SetValue("Publisher", "Antigravity Rust Host");
                        key.SetValue("DisplayIcon", rustExe + ",0");
                        key.SetValue("InstallLocation", installDir);
                        key.SetValue("UninstallString", "\"" + uninstallerPath + "\" --uninstall \"" + installDir + "\"");
                        key.SetValue("NoModify", 1, RegistryValueKind.DWord);
                        key.SetValue("NoRepair", 1, RegistryValueKind.DWord);
                        key.SetValue("EstimatedSize", 219500, RegistryValueKind.DWord); // ~214 MB in KB
                    }
                }
                log("Зарегистрировано в «Установка и удаление программ».");
            }

            report(100);
            log("Установка завершена успешно!");

            if (launchAfter)
            {
                Process.Start(new ProcessStartInfo
                {
                    FileName = rustExe,
                    WorkingDirectory = installDir,
                    UseShellExecute = true
                });
            }
        }

        public static void Uninstall(string installDir, bool removeRegistry, Action<string> log)
        {
            log("Удаление Antigravity Rust из: " + installDir);
            StopProcessesInDir(installDir, log);

            foreach (var lnk in new[] { DesktopShortcutPath(), StartMenuShortcutPath() })
            {
                try
                {
                    if (File.Exists(lnk))
                    {
                        File.Delete(lnk);
                        log("Удалён ярлык: " + lnk);
                    }
                }
                catch { }
            }

            if (removeRegistry)
            {
                try { Registry.CurrentUser.DeleteSubKeyTree(Program.UninstallKeyName, false); } catch { }
            }

            string selfPath = Path.GetFullPath(Assembly.GetExecutingAssembly().Location);
            string fullDir = Path.GetFullPath(installDir);
            bool selfInsideDir = selfPath.StartsWith(fullDir.TrimEnd('\\') + "\\", StringComparison.OrdinalIgnoreCase);

            if (Directory.Exists(fullDir))
            {
                if (!selfInsideDir)
                {
                    Directory.Delete(fullDir, true);
                    log("Папка удалена: " + fullDir);
                }
                else
                {
                    // Remove everything except running Uninstall.exe, then schedule self-cleanup
                    foreach (var sub in Directory.GetDirectories(fullDir))
                    {
                        try { Directory.Delete(sub, true); } catch { }
                    }
                    foreach (var f in Directory.GetFiles(fullDir))
                    {
                        if (!string.Equals(Path.GetFullPath(f), selfPath, StringComparison.OrdinalIgnoreCase))
                        {
                            try { File.Delete(f); } catch { }
                        }
                    }
                    Process.Start(new ProcessStartInfo
                    {
                        FileName = "cmd.exe",
                        Arguments = "/C ping 127.0.0.1 -n 3 >NUL & rmdir /S /Q \"" + fullDir + "\"",
                        CreateNoWindow = true,
                        UseShellExecute = false
                    });
                    log("Запланирована очистка папки после выхода.");
                }
            }
            log("Удаление завершено.");
        }

        private static void CreateShortcut(string shortcutPath, string targetPath, string workingDir, string iconPath, string description)
        {
            Directory.CreateDirectory(Path.GetDirectoryName(shortcutPath));
            Type shellType = Type.GetTypeFromProgID("WScript.Shell");
            object shell = Activator.CreateInstance(shellType);
            object shortcut = shellType.InvokeMember("CreateShortcut", BindingFlags.InvokeMethod, null, shell, new object[] { shortcutPath });
            Type scType = shortcut.GetType();
            scType.InvokeMember("TargetPath", BindingFlags.SetProperty, null, shortcut, new object[] { targetPath });
            scType.InvokeMember("WorkingDirectory", BindingFlags.SetProperty, null, shortcut, new object[] { workingDir });
            scType.InvokeMember("Description", BindingFlags.SetProperty, null, shortcut, new object[] { description });
            if (File.Exists(iconPath))
            {
                scType.InvokeMember("IconLocation", BindingFlags.SetProperty, null, shortcut, new object[] { iconPath + ",0" });
            }
            scType.InvokeMember("Save", BindingFlags.InvokeMethod, null, shortcut, null);
        }
    }

    internal sealed class SetupForm : Form
    {
        private readonly TextBox _dirBox;
        private readonly Button _browseBtn;
        private readonly CheckBox _chkDesktop;
        private readonly CheckBox _chkStartMenu;
        private readonly CheckBox _chkLaunch;
        private readonly Button _installBtn;
        private readonly Button _uninstallBtn;
        private readonly ProgressBar _progress;
        private readonly TextBox _logBox;
        private readonly Label _wv2Label;
        private readonly LinkLabel _wv2Link;
        private bool _busy;

        public SetupForm()
        {
            Text = Program.AppName + " v" + Program.AppVersion + " — Установщик";
            ClientSize = new Size(560, 445);
            FormBorderStyle = FormBorderStyle.FixedSingle;
            MaximizeBox = false;
            StartPosition = FormStartPosition.CenterScreen;
            BackColor = Color.FromArgb(17, 18, 22);
            ForeColor = Color.FromArgb(238, 240, 245);
            Font = new Font("Segoe UI", 9.5f);

            try
            {
                Icon = Icon.ExtractAssociatedIcon(Application.ExecutablePath);
            }
            catch { }

            var title = new Label
            {
                Text = Program.AppName + "  v" + Program.AppVersion,
                Font = new Font("Segoe UI Semibold", 15f),
                ForeColor = Color.White,
                AutoSize = true,
                Location = new Point(22, 18)
            };
            Controls.Add(title);

            var sub = new Label
            {
                Text = Program.IsLiteBuild
                    ? "Нативный Rust + WebView2 клиент без Electron (использует установленный language_server.exe)"
                    : "Автономная сборка: нативный Rust + WebView2 клиент + language_server.exe (без Electron)",
                ForeColor = Color.FromArgb(156, 163, 175),
                AutoSize = true,
                Location = new Point(23, 49)
            };
            Controls.Add(sub);

            string wv2Ver = InstallerCore.DetectWebView2Version();
            bool hasWv2 = !string.IsNullOrEmpty(wv2Ver);
            _wv2Label = new Label
            {
                Text = hasWv2
                    ? "WebView2 Runtime: " + wv2Ver + " (готов к работе)"
                    : "WebView2 Runtime не найден — нужен для отображения интерфейса",
                ForeColor = hasWv2 ? Color.FromArgb(74, 222, 128) : Color.FromArgb(251, 191, 36),
                AutoSize = true,
                Location = new Point(23, 74)
            };
            Controls.Add(_wv2Label);

            _wv2Link = new LinkLabel
            {
                Text = "Скачать WebView2",
                LinkColor = Color.FromArgb(96, 165, 250),
                AutoSize = true,
                Location = new Point(425, 74),
                Visible = !hasWv2
            };
            _wv2Link.LinkClicked += (s, e) =>
            {
                try { Process.Start(new ProcessStartInfo { FileName = Program.WebView2DownloadUrl, UseShellExecute = true }); } catch { }
            };
            Controls.Add(_wv2Link);

            var dirLabel = new Label
            {
                Text = "Папка установки:",
                ForeColor = Color.FromArgb(209, 213, 219),
                AutoSize = true,
                Location = new Point(23, 106)
            };
            Controls.Add(dirLabel);

            _dirBox = new TextBox
            {
                Text = InstallerCore.DefaultInstallDir(),
                Location = new Point(23, 128),
                Size = new Size(422, 26),
                BackColor = Color.FromArgb(27, 29, 36),
                ForeColor = Color.White,
                BorderStyle = BorderStyle.FixedSingle
            };
            _dirBox.TextChanged += (s, e) => RefreshButtons();
            Controls.Add(_dirBox);

            _browseBtn = new Button
            {
                Text = "Обзор...",
                Location = new Point(453, 127),
                Size = new Size(84, 27),
                FlatStyle = FlatStyle.Flat,
                BackColor = Color.FromArgb(38, 41, 52),
                ForeColor = Color.White
            };
            _browseBtn.FlatAppearance.BorderColor = Color.FromArgb(63, 68, 84);
            _browseBtn.Click += (s, e) =>
            {
                using (var dlg = new FolderBrowserDialog())
                {
                    dlg.SelectedPath = _dirBox.Text;
                    dlg.Description = "Выберите папку установки Antigravity Rust";
                    if (dlg.ShowDialog(this) == DialogResult.OK)
                        _dirBox.Text = dlg.SelectedPath;
                }
            };
            Controls.Add(_browseBtn);

            _chkDesktop = new CheckBox
            {
                Text = "Создать ярлык на Рабочем столе",
                Checked = true,
                AutoSize = true,
                Location = new Point(24, 166),
                ForeColor = Color.FromArgb(229, 231, 235)
            };
            Controls.Add(_chkDesktop);

            _chkStartMenu = new CheckBox
            {
                Text = "Создать ярлык в меню «Пуск»",
                Checked = true,
                AutoSize = true,
                Location = new Point(24, 191),
                ForeColor = Color.FromArgb(229, 231, 235)
            };
            Controls.Add(_chkStartMenu);

            _chkLaunch = new CheckBox
            {
                Text = "Запустить Antigravity Rust после установки",
                Checked = true,
                AutoSize = true,
                Location = new Point(24, 216),
                ForeColor = Color.FromArgb(229, 231, 235)
            };
            Controls.Add(_chkLaunch);

            _progress = new ProgressBar
            {
                Location = new Point(23, 250),
                Size = new Size(514, 14),
                Minimum = 0,
                Maximum = 100
            };
            Controls.Add(_progress);

            _logBox = new TextBox
            {
                Location = new Point(23, 274),
                Size = new Size(514, 106),
                Multiline = true,
                ReadOnly = true,
                ScrollBars = ScrollBars.Vertical,
                BackColor = Color.FromArgb(12, 13, 17),
                ForeColor = Color.FromArgb(190, 200, 215),
                BorderStyle = BorderStyle.FixedSingle,
                Font = new Font("Consolas", 8.5f)
            };
            Controls.Add(_logBox);

            _installBtn = new Button
            {
                Text = "Установить",
                Location = new Point(23, 394),
                Size = new Size(340, 34),
                FlatStyle = FlatStyle.Flat,
                BackColor = Color.FromArgb(37, 99, 235),
                ForeColor = Color.White,
                Font = new Font("Segoe UI Semibold", 10f)
            };
            _installBtn.FlatAppearance.BorderSize = 0;
            _installBtn.Click += async (s, e) => await OnInstallClick();
            Controls.Add(_installBtn);

            _uninstallBtn = new Button
            {
                Text = "Удалить",
                Location = new Point(373, 394),
                Size = new Size(164, 34),
                FlatStyle = FlatStyle.Flat,
                BackColor = Color.FromArgb(45, 48, 59),
                ForeColor = Color.FromArgb(248, 113, 113),
                Font = new Font("Segoe UI Semibold", 9.5f)
            };
            _uninstallBtn.FlatAppearance.BorderColor = Color.FromArgb(75, 80, 96);
            _uninstallBtn.Click += async (s, e) => await OnUninstallClick();
            Controls.Add(_uninstallBtn);

            AppendLog("Готов к установке " + Program.AppName + " v" + Program.AppVersion + ".");
            if (Program.IsLiteBuild)
            {
                string lsFound = InstallerCore.DetectOfficialLanguageServer();
                if (!string.IsNullOrEmpty(lsFound))
                    AppendLog("Официальный language_server.exe найден: " + lsFound);
                else
                    AppendLog("ВНИМАНИЕ: официальный Google Antigravity не найден. Сначала установи официальный Antigravity (нужен его language_server.exe).");
            }
            RefreshButtons();
        }

        private void AppendLog(string msg)
        {
            if (InvokeRequired)
            {
                BeginInvoke(new Action<string>(AppendLog), msg);
                return;
            }
            _logBox.AppendText(msg + Environment.NewLine);
        }

        private void SetProgress(int pct)
        {
            if (InvokeRequired)
            {
                BeginInvoke(new Action<int>(SetProgress), pct);
                return;
            }
            _progress.Value = Math.Max(0, Math.Min(100, pct));
        }

        private void RefreshButtons()
        {
            if (_busy)
            {
                _installBtn.Enabled = false;
                _uninstallBtn.Enabled = false;
                _browseBtn.Enabled = false;
                _dirBox.Enabled = false;
                return;
            }
            string dir = _dirBox.Text.Trim();
            bool installed = !string.IsNullOrEmpty(dir) && File.Exists(Path.Combine(dir, "antigravity-rust.exe"));
            _installBtn.Text = installed ? "Обновить / Переустановить" : "Установить";
            _installBtn.Enabled = !string.IsNullOrEmpty(dir);
            _uninstallBtn.Enabled = installed;
            _browseBtn.Enabled = true;
            _dirBox.Enabled = true;
        }

        private async Task OnInstallClick()
        {
            string dir = _dirBox.Text.Trim();
            bool desk = _chkDesktop.Checked;
            bool start = _chkStartMenu.Checked;
            bool launch = _chkLaunch.Checked;
            _busy = true;
            _logBox.Clear();
            SetProgress(0);
            RefreshButtons();

            try
            {
                await Task.Run(() => InstallerCore.Install(dir, desk, start, true, launch, AppendLog, SetProgress));
                MessageBox.Show(
                    Program.AppName + " v" + Program.AppVersion + " успешно установлен!\n\nПапка: " + dir,
                    Program.AppName,
                    MessageBoxButtons.OK,
                    MessageBoxIcon.Information);
            }
            catch (Exception ex)
            {
                AppendLog("ОШИБКА: " + ex.Message);
                MessageBox.Show("Ошибка установки:\n" + ex.Message, Program.AppName, MessageBoxButtons.OK, MessageBoxIcon.Error);
            }
            finally
            {
                _busy = false;
                RefreshButtons();
            }
        }

        private async Task OnUninstallClick()
        {
            string dir = _dirBox.Text.Trim();
            var confirm = MessageBox.Show(
                "Удалить " + Program.AppName + " из:\n" + dir + "\n\n(Ваши чаты и настройки в AppData не удаляются.)",
                Program.AppName + " — Удаление",
                MessageBoxButtons.YesNo,
                MessageBoxIcon.Question);
            if (confirm != DialogResult.Yes) return;

            _busy = true;
            _logBox.Clear();
            SetProgress(0);
            RefreshButtons();

            try
            {
                await Task.Run(() => InstallerCore.Uninstall(dir, true, AppendLog));
                SetProgress(100);
                MessageBox.Show(Program.AppName + " удалён.", Program.AppName, MessageBoxButtons.OK, MessageBoxIcon.Information);
            }
            catch (Exception ex)
            {
                AppendLog("ОШИБКА: " + ex.Message);
                MessageBox.Show("Ошибка удаления:\n" + ex.Message, Program.AppName, MessageBoxButtons.OK, MessageBoxIcon.Error);
            }
            finally
            {
                _busy = false;
                RefreshButtons();
            }
        }
    }
}
