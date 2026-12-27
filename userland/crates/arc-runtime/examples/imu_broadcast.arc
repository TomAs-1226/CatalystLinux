# imu_broadcast.arc — read the IMU attitude and broadcast it over CAN.
#
# Run on the simulator with:
#   cargo run -p catalyst-arc-runtime --bin arc-run -- examples/imu_broadcast.arc

let count 0
let period 100

loop:
    read yaw imu.yaw
    read pitch imu.pitch
    read roll imu.roll

    # yaw/pitch/roll are degrees. Report them, then put a marker byte and the
    # frame counter on CAN id 0x10.
    log info attitude yaw={yaw} pitch={pitch} roll={roll}
    can_send 0x10 0xA5 count

    add count count 1
    if count >= 5 goto done
    wait period
    goto loop

done:
    log info sent {count} frames
    halt
