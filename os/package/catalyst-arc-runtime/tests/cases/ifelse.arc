# An IF with no ELSE that is false, inside a LOOP: the LOOP still goes round.
SET n 0
LOOP 3
  IF n == 5
    PRINT "never"
  END
  ADD n 1
END
PRINT n
IF 1 == 1
  PRINT "yes"
ELSE
  PRINT "no"
END
IF 1 == 2
  PRINT "yes"
ELSE
  PRINT "no"
END
IF 2 >= 2
PRINT "ge"
END
