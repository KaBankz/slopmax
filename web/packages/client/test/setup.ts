// Loaded before every test (bunfig.toml): times of day in 24 hours, whatever
// the runtime's locale, as each test fixes the zone it shows times in. Tests
// of the 12-hour clock set it and put it back.
import { useHourCycle } from "../src/format.ts"

useHourCycle("h23")
