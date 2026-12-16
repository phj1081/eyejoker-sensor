# EyeJoker Sensor

Windows x64에서 PawnIO로 CPU 온도와 패키지 전력을 읽는 독립 실행 파일이다. 게임은 드라이버나 이 크레이트에 의존하지 않고 아래 공유 메모리만 읽으면 된다. 라이선스는 [LGPL-2.1-only](LICENSE-LGPL-2.1)이다. 드라이버와 모듈은 별도로 설치한다.

## 설치

1. [PawnIO 공식 사이트](https://pawnio.eu/)에서 서명된 Windows 드라이버를 설치한다.
2. 실행 파일이 있는 디렉터리에서 아래 PowerShell 명령으로 [PawnIO.Modules 0.2.12](https://github.com/namazso/PawnIO.Modules/releases/tag/0.2.12)를 검증하고 푼다.
3. `--check`의 두 측정 항목이 모두 true인지 확인한다. 장치 접근이 거부되면 도우미만 관리자 권한으로 실행한다. 게임은 일반 사용자 권한을 유지한다.

```powershell
$ErrorActionPreference = 'Stop'
$zip = 'release_0_2_12.zip'
$url = "https://github.com/namazso/PawnIO.Modules/releases/download/0.2.12/$zip"
Invoke-WebRequest -Uri $url -OutFile $zip
$expected = '09698897ce19b92f1043a2e322cfcf0b1fe823e0b576971b178a65244fb0af9d'
if ((Get-FileHash $zip -Algorithm SHA256).Hash -ne $expected) {
    throw 'PawnIO.Modules SHA-256 mismatch'
}
Expand-Archive -LiteralPath $zip -DestinationPath .\modules
.\eyejoker-sensor.exe --check
```

기본 위치는 실행 파일 옆의 `modules` 디렉터리다. 모든 모드에서 `--modules-dir <경로>`로 바꿀 수 있다. 도우미는 CPU에 맞는 파일 하나의 크기와 SHA-256을 검사하고 검증한 바이트만 드라이버에 전달한다.

| 파일 | 바이트 | SHA-256 |
| --- | ---: | --- |
| AMDFamily17.bin | 10652 | `dae74615761b78bdf064dfb3e136252ddcc6fc727d88f14738d0e5800d427a91` |
| IntelMSR.bin | 5452 | `30a5a302283de1e080dfee99e686eca91d7e53e911095cb91a320fb961f1ce12` |

## 실행

```powershell
.\eyejoker-sensor.exe --check
.\eyejoker-sensor.exe --once
.\eyejoker-sensor.exe --daemon --interval-ms 250 --parent-pid $PID
```

- `--check`는 공유 메모리를 만들지 않고 250ms 간격으로 두 번 측정한다. JSON의 `pawnio_installed`는 장치를 열 수 있었는지, `pawnio_version`은 드라이버 버전 문자열 또는 null, `modules_found`는 해당 CPU용 파일이 존재하는지를 나타낸다. `cpu_vendor`는 CPUID 벤더 문자열, `cpu_family`는 확장 패밀리를 반영한 10진수다. `can_read_temp`와 `can_read_power`가 모두 참이면 0, 그 외에는 1로 종료한다.
- `--once`는 두 번 측정해 250ms 동안의 평균 전력을 계산하고 한 번 게시한다. stdout JSON은 `cpu_temp_c`, `cpu_power_w`, `source`, `vendor`, `family`를 포함한다. 측정 불가 항목은 null이며 종료 코드는 1이다. 초기화 오류는 stderr로 출력한다. 마지막 핸들과 뷰가 닫히면 매핑도 사라지므로 종료 후 결과가 필요하면 stdout을 사용한다.
- `--daemon`은 첫 간격 후부터 계속 게시한다. 기본 간격은 250ms다. 게임이 시작할 때 게임 PID를 넘기면 도우미는 부모의 프로세스 핸들을 기다리며 부모 종료 시 함께 종료한다. PID가 이미 사라졌거나 더 새 프로세스로 바뀌었으면 즉시 종료하고, 감시 권한이 없으면 시작을 거부한다. Ctrl+C, Ctrl+Break, CRT SIGTERM을 처리한다. Windows 강제 종료는 SIGTERM을 전달하지 않는다. 콘솔 창을 숨기려면 호출 측에서 `CREATE_NO_WINDOW`를 사용한다.

## EyeJokerSensorV1 읽기

먼저 `Global\EyeJokerSensorV1`을 시도하고, 유효한 데이터를 얻지 못하면 `Local\EyeJokerSensorV1`을 시도한다. 도우미는 전역 매핑 생성 권한이 없으면 세션 매핑을 만든다. 전역 매핑은 SYSTEM과 관리자에게 전체 접근을, 인증된 사용자에게 `FILE_MAP_READ`만 부여한다. 기존 매핑에는 두 번째 게시자가 쓰지 않는다. 도우미를 재시작할 때 이전 뷰와 핸들을 닫아야 한다.

`OpenFileMappingW(FILE_MAP_READ, FALSE, name)`과 `MapViewOfFile(handle, FILE_MAP_READ, 0, 0, 128)`로 연다. 전체 크기는 128바이트이고 모든 숫자는 little-endian이다. 실수는 IEEE 754 binary32다.

| 오프셋 | 타입 | 필드 | 의미 |
| ---: | --- | --- | --- |
| 0 | u8[8] | magic | ASCII `EJSENS01`, 종단 NUL 없음 |
| 8 | u32 | version | 1 |
| 12 | u32 | seq | 쓰는 중 홀수, 게시 완료 짝수 |
| 16 | u64 | updated_unix_ms | UTC Unix 밀리초 |
| 24 | u32 | pid | 도우미 PID |
| 28 | u32 | flags | 아래 비트의 OR |
| 32 | f32 | cpu_temp_c | °C, 무효 시 NaN |
| 36 | f32 | cpu_power_w | W, 무효 시 NaN |
| 40 | u32 | cpu_freq_mhz | MHz, 미지원 시 0 |
| 44 | u32 | reserved_u32 | 0 |
| 48 | u8[80] | reserved | 모두 0 |

| 비트 | 이름 | 의미 |
| ---: | --- | --- |
| 0 | FLAG_CPU_TEMP | 온도 유효 |
| 1 | FLAG_CPU_POWER | 전력 유효 |
| 2 | FLAG_CPU_FREQ | 주파수 유효, 현재 미사용 |
| 8 | FLAG_AMD_SMU | AMD SMN/MSR |
| 9 | FLAG_INTEL_MSR | Intel MSR |

1. 오프셋 12에서 정렬된 32비트 원자적 acquire 읽기로 `seq1`을 얻는다. 홀수이면 재시도한다.
2. 32개의 32비트 값을 원자적으로 읽어 개인 버퍼에 복사한다. acquire fence 뒤에 매핑에서 `seq2`를 다시 읽는다. `seq1 == seq2 == 복사본.seq`이고 짝수일 때만 사용한다. 재시도 횟수는 제한한다.
3. magic과 version을 검사한다. 갱신 시각이 0, 미래 또는 5000ms 초과 과거이면 폐기한다. 유효 비트가 있는 항목만 읽고 온도는 −20~150°C, 전력은 0~1000W 범위의 유한값인지 확인한다. 오래된 뷰는 해제하고 핸들을 닫은 뒤 다시 연결한다.

## 측정 기준

- AMD Zen 1~5, 패밀리 17h~1Ah(9800X3D 포함)는 [AMDFamily17](https://github.com/namazso/PawnIO.Modules/blob/0.2.12/AMDFamily17.p)로 SMN 0x59800을 읽는다. `Global\Access_PCI`가 있으면 최대 25ms 기다리고 해당 읽기 직후 해제한다. [Linux k10temp](https://github.com/torvalds/linux/blob/master/drivers/hwmon/k10temp.c)의 확장 범위와 초기 Ryzen/Threadripper Tctl 보정을 적용한다. source는 `amd_smu`다.
- Intel Core 6~15세대와 Core Ultra는 [IntelMSR](https://github.com/namazso/PawnIO.Modules/blob/0.2.12/IntelMSR.p)로 TjMax에서 디지털 판독값을 뺀다. 패키지 상태의 유효 비트가 없거나 읽기에 실패하면 현재 코어 온도를 시도한다. JSON source는 각각 `intel_msr`, `intel_msr_core_fallback`이다. V1의 Intel 플래그는 두 경우를 구분하지 않는다.
- 전력은 패키지 에너지의 하위 32비트 증가량에 단위를 곱하고 실제 단조 시계 경과 시간으로 나눈 값이다. 한 번의 카운터 순환을 처리하며 읽기 실패 후 두 번의 정상 샘플이 필요하다. 단일 CPU 패키지를 대상으로 한다.
- 장치 경로는 `\\?\GLOBALROOT\Device\PawnIO`다. [제어 코드](https://github.com/namazso/PawnIO/blob/9d52965895588b0ffa3703b72eec75ba19f4ccc0/PawnIO/include/pawnio_um.h)와 [pawnio_execute_nt](https://github.com/namazso/PawnIO/blob/9d52965895588b0ffa3703b72eec75ba19f4ccc0/PawnIOLib/PawnIOLib.cpp)에 따라 32바이트 NUL 패딩 함수명 뒤에 주소 u64 하나를 붙이고 u64 하나를 받는다.

## 검증

이 디렉터리에서 실행한다.

```sh
cargo fmt -- --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release --target x86_64-pc-windows-msvc
```

Linux 테스트는 레지스터 해석, 모의 샘플링, 호출 형식, 공유 메모리 게시 및 검증, 인수 처리를 확인한다. 실제 Windows에서는 각 CPU에서 `--check`와 `--once`를 실행하고 일반 사용자로 전역 매핑을 읽어 값의 갱신을 확인한다. 부모 프로세스를 종료해 도우미도 종료되는지 확인한다.
