# Windows PowerShell 5.1 provides the desktop UI Automation assemblies.
[CmdletBinding()]
param(
  [Parameter(Mandatory)][int]$ApplicationId,
  [Parameter(Mandatory)][ValidateSet('first', 'upgrade', 'restart')][string]$Phase,
  [switch]$Historical
)
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or [IntPtr]::Size -ne 8) {
  throw 'Run only on a disposable hosted x64 runner.'
}
Add-Type -AssemblyName WindowsBase, UIAutomationTypes, UIAutomationClient
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class InstalledWindow {
  [StructLayout(LayoutKind.Sequential)] struct Point { public int x, y; }
  [StructLayout(LayoutKind.Sequential)] struct Rect { public int left, top, right, bottom; }
  [StructLayout(LayoutKind.Explicit, Size=40)] struct Input {
    [FieldOffset(0)] public uint kind;
    [FieldOffset(8)] public ushort key;
    [FieldOffset(12)] public uint keyFlags;
    [FieldOffset(20)] public uint mouseFlags;
  }
  [DllImport("user32.dll")] static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr window);
  [DllImport("user32.dll")] static extern bool IsIconic(IntPtr window);
  [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr window, out Rect rect);
  [DllImport("user32.dll")] static extern bool SetForegroundWindow(IntPtr window);
  [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] static extern IntPtr WindowFromPoint(Point point);
  [DllImport("user32.dll")] static extern IntPtr GetAncestor(IntPtr window, uint flags);
  [DllImport("user32.dll")] static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] static extern uint SendInput(uint count, Input[] inputs, int size);
  public static void Focus(IntPtr window) {
    SetProcessDPIAware();
    SetForegroundWindow(window);
  }
  public static void Check(IntPtr window) {
    if (!IsWindowVisible(window) || IsIconic(window) || GetForegroundWindow() != window)
      throw new Exception("The original window is no longer visible and focused.");
  }
  static void Send(Input down, Input up) {
    if (SendInput(2, new Input[] { down, up }, Marshal.SizeOf(typeof(Input))) != 2)
      throw new Exception("Windows did not deliver both input events.");
  }
  public static void Enter(IntPtr window) {
    Check(window);
    Send(new Input { kind=1, key=13 }, new Input { kind=1, key=13, keyFlags=2 });
  }
  public static void Click(IntPtr window, int x, int y) {
    Check(window);
    if (GetAncestor(WindowFromPoint(new Point { x=x, y=y }), 2) != window || !SetCursorPos(x,y))
      throw new Exception("Pointer target outside the application.");
    System.Threading.Thread.Sleep(120);
    Check(window);
    if (GetAncestor(WindowFromPoint(new Point { x=x, y=y }), 2) != window)
      throw new Exception("Pointer target changed.");
    Send(new Input { mouseFlags=2 }, new Input { mouseFlags=4 });
  }
  public static void ClickMargin(IntPtr window) {
    Rect r;
    if (!GetWindowRect(window, out r)) throw new Exception("Missing window bounds.");
    Click(window, Math.Max(16, r.left+36), (r.top+r.bottom)/2);
  }
}
'@

$deadline = [DateTime]::UtcNow.AddSeconds(30)
do {
  $app = Get-Process -Id $ApplicationId
  $handle = $app.MainWindowHandle
  if ($handle -ne [IntPtr]::Zero -and $app.Responding) { break }
  Start-Sleep -Milliseconds 150
} while ([DateTime]::UtcNow -lt $deadline)
if ($handle -eq [IntPtr]::Zero) { throw 'No visible application window.' }
[InstalledWindow]::Focus($handle)
$root = [Windows.Automation.AutomationElement]::FromHandle($handle)
$buttons = [Windows.Automation.PropertyCondition]::new(
  [Windows.Automation.AutomationElement]::ControlTypeProperty, [Windows.Automation.ControlType]::Button)
function Find-InstalledButton([string]$Pattern) {
  $elements = $root.FindAll([Windows.Automation.TreeScope]::Descendants, $buttons)
  foreach ($item in $elements) {
    try {
      if ($item.Current.Name -match $Pattern -and $item.Current.IsEnabled) { return $item }
    } catch [Windows.Automation.ElementNotAvailableException] { continue }
  }
}
function Wait-InstalledButton([string]$Pattern, [switch]$Gone, [DateTime]$Until = [DateTime]::UtcNow.AddSeconds(15)) {
  do {
    $item = Find-InstalledButton $Pattern
    if ($Gone -and $null -eq $item) { return }
    if (!$Gone -and $null -ne $item) { return $item }
    Start-Sleep -Milliseconds 150
  } while ([DateTime]::UtcNow -lt $until)
  $count = $root.FindAll([Windows.Automation.TreeScope]::Descendants, $buttons).Count
  throw "Control check timed out for $Pattern (buttons=$count, should disappear=$Gone)"
}
function Invoke-InstalledClick($Button) {
  $point = $Button.GetClickablePoint()
  [InstalledWindow]::Click($handle, [int]$point.X, [int]$point.Y)
}
# Historical installers can discover a newer stable release during setup.
# Dismiss only the verified banner. Never invoke the update action.
function Close-HistoricalBanner([DateTime]$Until) {
  $updateAction = '^Update & Restart$'
  if (!$Historical) { return $false }
  $action = Find-InstalledButton $updateAction
  if ($null -eq $action) { return $false }

  # The historic WebView has an icon-only button immediately after the action.
  # Its title may surface as Name or HelpText. Never match the window's Close.
  $walker = [Windows.Automation.TreeWalker]::ControlViewWalker
  $dismiss = $null
  do {
    $adjacent = @()
    try {
      $bounds = $action.Current.BoundingRectangle
      $next = $walker.GetNextSibling($action)
      foreach ($item in $root.FindAll([Windows.Automation.TreeScope]::Descendants, $buttons)) {
        $info = $item.Current
        if (!$info.IsEnabled -or $info.IsOffscreen -or $info.ProcessId -ne $action.Current.ProcessId) { continue }
        $rect = $info.BoundingRectangle
        $gap = $rect.Left - $bounds.Right
        if ($bounds.Height -le 0 -or $rect.Width -le 0 -or $rect.Width -gt $bounds.Height * 1.25) { continue }
        if ($gap -lt 0 -or $gap -gt $bounds.Height -or $rect.Top -ge $bounds.Bottom -or $rect.Bottom -le $bounds.Top) { continue }
        $named = $info.Name -eq 'Close' -or $info.HelpText -eq 'Close'
        $sibling = $null -ne $next -and [Windows.Automation.Automation]::Compare($next, $item)
        if ($named -or ($sibling -and !$info.Name -and !$info.HelpText)) { $adjacent += $item }
      }
      if ($adjacent.Count -eq 1) { $dismiss = $adjacent[0]; break }
    } catch [Windows.Automation.ElementNotAvailableException] {
      $action = Wait-InstalledButton $updateAction -Until $Until
    }
    Start-Sleep -Milliseconds 150
  } while ([DateTime]::UtcNow -lt $Until)
  if ($null -eq $dismiss) { throw "Updater dismissal was ambiguous (adjacent=$($adjacent.Count))." }
  Write-Host '[windows-interaction] dismiss historical updater banner'
  $dismiss.SetFocus()
  Start-Sleep -Milliseconds 200
  if (![Windows.Automation.Automation]::Compare($dismiss, [Windows.Automation.AutomationElement]::FocusedElement)) {
    throw 'Updater close did not receive keyboard focus.'
  }
  [InstalledWindow]::Enter($handle)
  Wait-InstalledButton $updateAction -Gone -Until $Until
  foreach ($item in $root.FindAll([Windows.Automation.TreeScope]::Descendants, $buttons)) {
    try {
      if ([Windows.Automation.Automation]::Compare($item, $dismiss)) { throw 'Updater close is still present.' }
    } catch [Windows.Automation.ElementNotAvailableException] { continue }
  }
  return $true
}
$theme = '^Switch to (Light|Dark) Mode$'
$consent = '^No thanks$'
Write-Host "[windows-interaction] $Phase window $handle, waiting for the first screen"
if ($Phase -eq 'first') { $null = Wait-InstalledButton $consent }
else {
  $null = Wait-InstalledButton $theme
  if (Find-InstalledButton $consent) { throw 'Reporting preference lost during upgrade or restart.' }
}
if ($Phase -eq 'restart') {
  Write-Host '[windows-interaction] idle control'
  Start-Sleep -Milliseconds 5500
}
Write-Host '[windows-interaction] pointer movement and blank margin click'
[InstalledWindow]::ClickMargin($handle)
if ($Phase -eq 'first') {
  Write-Host '[windows-interaction] decline crash reporting'
  Invoke-InstalledClick (Wait-InstalledButton $consent)
  Wait-InstalledButton $consent -Gone
}
Write-Host '[windows-interaction] theme click'
$toggle = Wait-InstalledButton $theme
$themeDeadline = [DateTime]::UtcNow.AddSeconds(15)
$dismissed = Close-HistoricalBanner $themeDeadline
if ($dismissed) { $toggle = Wait-InstalledButton $theme -Until $themeDeadline }
$original = '^' + [regex]::Escape($toggle.Current.Name) + '$'
$opposite = if ($toggle.Current.Name -match 'Light') { '^Switch to Dark Mode$' } else { '^Switch to Light Mode$' }
Invoke-InstalledClick $toggle
# A banner can arrive between finding the toggle and sending the mouse input.
# Recover once, only with the banner present and the original label unchanged.
if ($Historical -and !$dismissed) {
  while ([DateTime]::UtcNow -lt $themeDeadline) {
    if (Find-InstalledButton $opposite) { break }
    if ((Find-InstalledButton $original) -and (Close-HistoricalBanner $themeDeadline)) {
      if (!(Find-InstalledButton $opposite)) {
        Invoke-InstalledClick (Wait-InstalledButton $original -Until $themeDeadline)
      }
      break
    }
    Start-Sleep -Milliseconds 150
  }
}
$null = Wait-InstalledButton $opposite -Until $themeDeadline
Write-Host '[windows-interaction] keyboard and help'
$help = Wait-InstalledButton '^How do I get my API credentials\?$'
$help.SetFocus()
Start-Sleep -Milliseconds 200
if (![Windows.Automation.AutomationElement]::FocusedElement.Current.Name.Equals($help.Current.Name)) {
  throw 'Help did not receive keyboard focus.'
}
[InstalledWindow]::Enter($handle)
$close = '^Close help$'
$null = Wait-InstalledButton $close
Start-Sleep -Milliseconds 300
Invoke-InstalledClick (Wait-InstalledButton $close)
Wait-InstalledButton $close -Gone
$null = Wait-InstalledButton $opposite
$app.Refresh()
[InstalledWindow]::Check($handle)
if (!$app.Responding -or $app.MainWindowHandle -ne $handle) { throw 'The installed window was replaced or stopped responding.' }
