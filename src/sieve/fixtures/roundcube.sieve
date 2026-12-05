require ["copy","date","fileinto","relational","vacation"];
# rule:[Forwarding]
if true
{
	redirect :copy "copy@example.test";
}
# rule:[Out of Office]
if allof (currentdate :zone "+0800" :value "ge" "date" "2026-12-20", currentdate :zone "+0800" :value "le" "date" "2027-01-03")
{
	vacation :days 3 :subject "Away" "I am away until Monday.";
}
# rule:[Zebra to Archive]
if false # allof (header :contains "subject" "zebra")
{
	fileinto "Archive";
}
