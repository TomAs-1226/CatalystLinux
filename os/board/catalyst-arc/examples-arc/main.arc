# A Catalyst Arc program package, as `arc` runs it.
#
# This is the `main.arc` script. A package also carries a `manifest` (key =
# value lines). Pack it with:
#
#   tar -czf blink.arc manifest main.arc
#
# then run it on the board:
#
#   arc run blink.arc
#
# The verbs are documented in the runtime's arc.h. Briefly: SET assigns a
# register, PRINT writes text/values, SLEEP pauses in milliseconds, GPIO writes
# a named line, GPIORD reads one, SENSOR reads an IIO sensor, CANSEND sends a
# CAN frame, and LOOP/IF/ELSE/END/GOTO/LABEL/STOP steer control flow.

# Blink the status LED ten times: 200 ms on, 200 ms off.
SET count 10
LOOP count
  GPIO STATUS_LED 1
  SLEEP 200
  GPIO STATUS_LED 0
  SLEEP 200
END
PRINT "done blinking"

# Read the die temperature and every digital input, and print them.
SENSOR TEMP temp
PRINT "die temp (milliC) =" temp
GPIORD DI1 d1
GPIORD DI2 d2
PRINT "DI1 =" d1 " DI2 =" d2

# Report a CAN frame: 29-bit id 0x0A080400, two bytes of a heartbeat.
CANSEND 0A080400 00 00

STOP
