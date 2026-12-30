# 指定した秒数の、プロセスの CPU(1 コア = 100%)とメモリを測る。引数: 作業フォルダ名 待つ秒 測る秒
# 試験のときだけ動く見張りのスレッドの分は、分けて出す。
param($name, $wait, $secs)
Start-Sleep $wait
$p = Get-CimInstance Win32_Process -Filter "Name='receiver.exe'" | ? { $_.CommandLine -like "*app-$name *" } | select -First 1
$q = Get-Process -Id $p.ProcessId
$id = 0
$m = Select-String -Path "app-$name\log.txt" -Pattern 'watchman thread (\d+)' -ErrorAction SilentlyContinue | select -Last 1
if ($m) { $id = [int]$m.Matches[0].Groups[1].Value }
function Guard($q) { $t = $q.Threads | ? { $_.Id -eq $id }; if ($t) { $t.TotalProcessorTime.TotalMilliseconds } else { 0 } }
$g = Guard $q; $a = $q.TotalProcessorTime.TotalMilliseconds; $t = [Diagnostics.Stopwatch]::StartNew()
Start-Sleep $secs; $q = Get-Process -Id $p.ProcessId
$e = $t.ElapsedMilliseconds; $all = $q.TotalProcessorTime.TotalMilliseconds - $a; $w = (Guard $q) - $g
"{0}: cpu {1:N2}% of one core (test guard {2:N2}%, app {3:N2}%), working set {4:N0} MB, private {5:N0} MB" -f $name, ($all / $e * 100), ($w / $e * 100), (($all - $w) / $e * 100), ($q.WorkingSet64 / 1MB), ($q.PrivateMemorySize64 / 1MB)
