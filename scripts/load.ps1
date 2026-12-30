# 指定した秒数の、プロセスの CPU(1 コア = 100%)とメモリを測る。引数: 作業フォルダ名 待つ秒 測る秒
param($name, $wait, $secs)
Start-Sleep $wait
$p = Get-CimInstance Win32_Process -Filter "Name='receiver.exe'" | ? { $_.CommandLine -like "*app-$name *" } | select -First 1
$q = Get-Process -Id $p.ProcessId
$a = $q.TotalProcessorTime.TotalMilliseconds; $t = [Diagnostics.Stopwatch]::StartNew()
Start-Sleep $secs; $q.Refresh()
"{0}: cpu {1:N2}% of one core, working set {2:N0} MB, private {3:N0} MB" -f $name, (($q.TotalProcessorTime.TotalMilliseconds - $a) / $t.ElapsedMilliseconds * 100), ($q.WorkingSet64 / 1MB), ($q.PrivateMemorySize64 / 1MB)
